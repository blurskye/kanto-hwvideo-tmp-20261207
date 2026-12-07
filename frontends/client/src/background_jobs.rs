//! Read-only streaming of retained background command output.
use crate::connection::{ClientError, ClientSession, Reply};
use kanto_contracts::tools::project::{JobOutput, JobOutputRequest};
use std::future::Future;

pub trait BackgroundJobOutputEvents {
    fn next(&mut self) -> impl Future<Output = Result<Option<JobOutput>, ClientError>>;
}

pub trait BackgroundJobOutputConnection {
    type OutputEvents: BackgroundJobOutputEvents;

    fn stream_background_job_output(
        &self,
        request: JobOutputRequest,
    ) -> impl Future<Output = Result<Self::OutputEvents, ClientError>>;
}

impl<C: BackgroundJobOutputConnection> ClientSession<C> {
    pub async fn stream_background_job_output(
        &self,
        request: JobOutputRequest,
    ) -> Reply<C::OutputEvents> {
        self.reply(
            self.connection()
                .stream_background_job_output(request)
                .await,
        )
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
mod transport {
    use super::*;
    use crate::service::{Body, Deadline, FramedJson, ServiceConnection, Transport};
    use serde_json::json;

    pub struct BackgroundJobOutputStream<B> {
        frames: FramedJson<B, JobOutput>,
        job_id: String,
        finished: bool,
    }

    impl<T: Transport> BackgroundJobOutputConnection for ServiceConnection<T> {
        type OutputEvents = BackgroundJobOutputStream<T::Body>;

        async fn stream_background_job_output(
            &self,
            request: JobOutputRequest,
        ) -> Result<Self::OutputEvents, ClientError> {
            if !request.is_valid() {
                return Err(ClientError::InvalidRequest);
            }
            let body = self
                .0
                .post(
                    "/api/conversations/jobs/output/stream",
                    json!({"request": request}),
                    Deadline::Stream,
                )
                .await?;
            Ok(BackgroundJobOutputStream {
                frames: FramedJson::bounded(body, 512 * 1024),
                job_id: request.job_id,
                finished: false,
            })
        }
    }

    impl<B: Body> BackgroundJobOutputEvents for BackgroundJobOutputStream<B> {
        async fn next(&mut self) -> Result<Option<JobOutput>, ClientError> {
            if self.finished {
                return Ok(None);
            }
            let result = self.frames.next_item().await.and_then(|item| match item {
                Some(frame) if frame.job_id == self.job_id && frame.next_offset >= 0 => Ok(frame),
                Some(_) => Err(ClientError::InvalidResponse),
                None => Err(ClientError::Offline),
            });
            if !matches!(&result, Ok(frame) if frame.status == "running") {
                self.finished = true;
                self.frames.close();
            }
            result.map(Some)
        }
    }
}
