use super::{matches_request, RequestOwner};
use crate::connection::Session;
use kanto_client::connection::ClientError;

#[derive(Clone)]
pub(in crate::tui) struct Request<T> {
    pub owner: RequestOwner,
    pub operation: T,
}
impl<T> Request<T> {
    pub(super) fn matches(&self, owner: &RequestOwner) -> bool {
        matches_request(&self.owner, owner)
    }
    pub(super) fn expired(&self, session: &Session, selection: u64) -> bool {
        !self.owner.is_current(
            self.owner.tab,
            session,
            selection,
            self.owner.request_generation,
        )
    }
}

pub(in crate::tui) struct Reply<T> {
    pub owner: RequestOwner,
    pub result: Result<T, ClientError>,
}
pub(super) enum Action<T> {
    Request(T),
    Closed,
    Quit,
}
