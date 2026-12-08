//! Human desktop lifecycle, frames and lease-bound input.
use crate::{
    connection::{ClientError, ClientSession, Reply},
    service::{Body, Deadline, FramedJson, ServiceConnection, Transport},
};
use kanto_contracts::{
    browser::{BrowserStreamEvent, MAX_VIDEO_DATA},
    desktops::{DesktopReply, DesktopRequest, DesktopStreamRequest},
};
use serde_json::json;

impl<T: Transport> ServiceConnection<T> {
    pub async fn desktop(&self, request: DesktopRequest) -> Result<DesktopReply, ClientError> {
        self.json("/api/conversations/desktop", json!({"request":request}))
            .await
    }

    pub async fn stream_desktop(
        &self,
        request: DesktopStreamRequest,
    ) -> Result<DesktopStream<T::Body>, ClientError> {
        let body = self
            .0
            .post(
                "/api/conversations/desktop/stream",
                json!({"request":request}),
                Deadline::Stream,
            )
            .await?;
        Ok(DesktopStream {
            frames: FramedJson::bounded(body, MAX_VIDEO_DATA + 4096),
        })
    }
}

impl<T: Transport> ClientSession<ServiceConnection<T>> {
    pub async fn desktop(&self, request: DesktopRequest) -> Reply<DesktopReply> {
        self.reply(self.connection().desktop(request).await)
    }

    pub async fn stream_desktop(
        &self,
        request: DesktopStreamRequest,
    ) -> Reply<DesktopStream<T::Body>> {
        self.reply(self.connection().stream_desktop(request).await)
    }
}

pub struct DesktopStream<B> {
    frames: FramedJson<B, BrowserStreamEvent>,
}

impl<B: Body> DesktopStream<B> {
    pub async fn next(&mut self) -> Result<Option<BrowserStreamEvent>, ClientError> {
        let next = self.frames.next_item().await?;
        match &next {
            Some(BrowserStreamEvent::Video { data, .. }) if data.len() <= MAX_VIDEO_DATA => {}
            Some(BrowserStreamEvent::Gap { .. }) => {}
            Some(BrowserStreamEvent::Ended { .. }) => self.frames.close(),
            None => {}
            _ => {
                self.frames.close();
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(next)
    }
}
