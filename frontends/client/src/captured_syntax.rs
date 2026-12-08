//! Same typed captured-evidence read over HTTP/Iroh/authenticated SSR transport.
use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
};
use kanto_contracts::conversations::captured_syntax::*;
use std::future::Future;
#[cfg(all(test, feature = "in-process-client"))]
mod tests;

/// Hash exact source bytes locally before awaiting a syntax read. This carries
/// no authority and does not parse; the runtime independently hashes storage.
pub fn source_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut encoded = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        write!(&mut encoded, "{byte:02x}").expect("formatting into a String cannot fail");
    }
    encoded
}

#[cfg(test)]
#[test]
fn digest_preserves_exact_source_bytes_and_lowercase_sha256() {
    assert_eq!(
        source_digest(""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        source_digest("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_ne!(source_digest("a\r\n"), source_digest("a\n"));
    assert_ne!(source_digest("é"), source_digest("e\u{301}"));
}

pub trait CapturedSyntaxConnection {
    fn captured_tool_syntax(
        &self,
        request: CapturedSyntaxRequest,
    ) -> impl Future<Output = Result<CapturedSyntaxView, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> CapturedSyntaxConnection for ServiceConnection<T> {
    async fn captured_tool_syntax(
        &self,
        request: CapturedSyntaxRequest,
    ) -> Result<CapturedSyntaxView, ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let view: CapturedSyntaxView = self
            .json(
                "/api/conversations/captured-syntax",
                serde_json::json!({"request": &request}),
            )
            .await?;
        if !view.valid_for(&request) {
            return Err(ClientError::Incompatible);
        }
        Ok(view)
    }
}
