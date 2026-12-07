//! Typed selected-runtime calls. Backend parser lifetime never owns UI buffers.
#[cfg(test)]
mod tests;
use crate::{
    connection::{ClientError, ClientSession, Reply},
    service::{ServiceConnection, Transport},
};
use kanto_contracts::lsp::{KnownLspServer, LspResult, LspServerConfig};
use kanto_contracts::projects::language::*;
use serde_json::json;
use std::future::Future;

pub trait LanguageConnection {
    fn trusted_language_servers(
        &self,
    ) -> impl Future<Output = Result<Vec<TrustedServerView>, ClientError>>;
    /// The servers the daemon knows, each with where it is installed on the daemon's machine.
    fn known_language_servers(
        &self,
    ) -> impl Future<Output = Result<Vec<KnownLspServer>, ClientError>>;
    fn open_language_document(
        &self,
        request: OpenDocument,
    ) -> impl Future<Output = Result<DocumentOpened, ClientError>>;
    fn change_language_document(
        &self,
        request: ChangeDocument,
    ) -> impl Future<Output = Result<DocumentVersion, ClientError>>;
    fn project_syntax(
        &self,
        request: SyntaxRequest,
    ) -> impl Future<Output = Result<SyntaxView, ClientError>>;
    fn project_language_operation(
        &self,
        request: LanguageRequest,
    ) -> impl Future<Output = Result<LanguageReply, ClientError>>;
    fn validate_language_edits(
        &self,
        request: ValidateEdits,
    ) -> impl Future<Output = Result<Vec<BufferEditProposal>, ClientError>>;
    fn close_language_document(
        &self,
        request: DocumentVersion,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn cancel_language_request(
        &self,
        request: CancelLanguageRequest,
    ) -> impl Future<Output = Result<(), ClientError>>;
    /// Registers a server the daemon may run. Only an administrator can register one.
    fn register_language_server(
        &self,
        server: LspServerConfig,
    ) -> impl Future<Output = Result<(), ClientError>>;
}
impl<T: Transport> LanguageConnection for ServiceConnection<T> {
    async fn trusted_language_servers(&self) -> Result<Vec<TrustedServerView>, ClientError> {
        self.json("/api/lsp/list-servers", json!({})).await
    }
    async fn known_language_servers(&self) -> Result<Vec<KnownLspServer>, ClientError> {
        self.json("/api/lsp/known-servers", json!({})).await
    }
    async fn open_language_document(
        &self,
        request: OpenDocument,
    ) -> Result<DocumentOpened, ClientError> {
        self.json("/api/projects/language/open", json!({"request":request}))
            .await
    }
    async fn change_language_document(
        &self,
        request: ChangeDocument,
    ) -> Result<DocumentVersion, ClientError> {
        self.json("/api/projects/language/change", json!({"request":request}))
            .await
    }
    async fn project_syntax(&self, request: SyntaxRequest) -> Result<SyntaxView, ClientError> {
        self.json("/api/projects/language/syntax", json!({"request":request}))
            .await
    }
    async fn project_language_operation(
        &self,
        request: LanguageRequest,
    ) -> Result<LanguageReply, ClientError> {
        self.json("/api/projects/language/lsp", json!({"request":request}))
            .await
    }
    async fn validate_language_edits(
        &self,
        request: ValidateEdits,
    ) -> Result<Vec<BufferEditProposal>, ClientError> {
        self.json(
            "/api/projects/language/validate-edits",
            json!({"request":request}),
        )
        .await
    }
    async fn close_language_document(&self, request: DocumentVersion) -> Result<(), ClientError> {
        self.json("/api/projects/language/close", json!({"request":request}))
            .await
    }
    async fn cancel_language_request(
        &self,
        request: CancelLanguageRequest,
    ) -> Result<(), ClientError> {
        self.json("/api/projects/language/cancel", json!({"request":request}))
            .await
    }
    async fn register_language_server(&self, server: LspServerConfig) -> Result<(), ClientError> {
        self.save_language_registration(server, false).await
    }
}
impl<T: Transport> ServiceConnection<T> {
    /// Registers a discovered server only if no trusted configuration has its ID.
    pub async fn register_language_server_if_absent(
        &self,
        server: LspServerConfig,
    ) -> Result<(), ClientError> {
        self.save_language_registration(server, true).await
    }

    async fn save_language_registration(
        &self,
        server: LspServerConfig,
        if_absent: bool,
    ) -> Result<(), ClientError> {
        let result: LspResult = self
            .json(
                "/api/lsp/register",
                json!({"config": server, "if_absent": if_absent}),
            )
            .await?;
        if result.ok {
            Ok(())
        } else {
            Err(ClientError::InvalidResponse)
        }
    }
}
impl<C: LanguageConnection> ClientSession<C> {
    pub async fn trusted_language_servers(&self) -> Reply<Vec<TrustedServerView>> {
        self.reply(self.connection().trusted_language_servers().await)
    }
    fn language_scope(&self, scope: &LanguageScope) -> Result<(), ClientError> {
        let context = self.context();
        if context.runtime_id != scope.runtime_id
            || context.project_directory_id.as_deref() != Some(scope.project_directory_id.as_str())
        {
            return Err(ClientError::StaleContext);
        }
        Ok(())
    }
    pub async fn open_language_document(&self, request: OpenDocument) -> Reply<DocumentOpened> {
        self.reply(
            async {
                self.language_scope(&request.scope)?;
                let scope = request.scope.clone();
                let revision = request.revision;
                let opened = self.connection().open_language_document(request).await?;
                if opened.document.scope != scope
                    || opened.document.revision != revision
                    || opened.document.document_id.is_empty()
                {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(opened)
            }
            .await,
        )
    }
    pub async fn change_language_document(
        &self,
        request: ChangeDocument,
    ) -> Reply<DocumentVersion> {
        self.reply(
            async {
                self.language_scope(&request.document.scope)?;
                let expected = DocumentVersion {
                    revision: request.next_revision,
                    ..request.document.clone()
                };
                let version = self.connection().change_language_document(request).await?;
                if version != expected {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(version)
            }
            .await,
        )
    }
    pub async fn project_syntax(&self, request: SyntaxRequest) -> Reply<SyntaxView> {
        self.reply(
            async {
                self.language_scope(&request.document.scope)?;
                let expected = request.document.clone();
                let range = request.range;
                let view = self.connection().project_syntax(request).await?;
                if view.document != expected || view.queried_range != range {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(view)
            }
            .await,
        )
    }
    pub async fn project_language_operation(
        &self,
        request: LanguageRequest,
    ) -> Reply<LanguageReply> {
        self.reply(
            async {
                self.language_scope(&request.document.scope)?;
                let expected = request.document.clone();
                let request_id = request.request_id.clone();
                let reply = self
                    .connection()
                    .project_language_operation(request)
                    .await?;
                if reply.document != expected || reply.request_id != request_id {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(reply)
            }
            .await,
        )
    }
    pub async fn validate_language_edits(
        &self,
        request: ValidateEdits,
    ) -> Reply<Vec<BufferEditProposal>> {
        self.reply(
            async {
                self.language_scope(&request.scope)?;
                let expected = request.proposals.clone();
                let proposals = self.connection().validate_language_edits(request).await?;
                if proposals != expected {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(proposals)
            }
            .await,
        )
    }
    pub async fn close_language_document(&self, request: DocumentVersion) -> Reply<()> {
        self.reply(
            async {
                self.language_scope(&request.scope)?;
                self.connection().close_language_document(request).await
            }
            .await,
        )
    }
    pub async fn cancel_language_request(&self, request: CancelLanguageRequest) -> Reply<()> {
        self.reply(
            async {
                self.language_scope(&request.document.scope)?;
                self.connection().cancel_language_request(request).await
            }
            .await,
        )
    }
}
