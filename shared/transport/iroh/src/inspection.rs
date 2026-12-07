//! Read-only ticket verification for native enrollment.

use std::{fmt, str::FromStr};

use kanto_contracts::machines::IrohTicketInspection;

use crate::{BootstrapClient, BootstrapResponse, ExchangeError, InvitationPurpose, KantoTicket};

#[derive(Debug)]
pub enum InspectionError {
    Exchange(ExchangeError),
    Refused { code: String, message: String },
}

impl fmt::Display for InspectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exchange(error) => fmt::Display::fmt(error, formatter),
            Self::Refused { code, .. } if code == "invitation_invalid" => formatter.write_str(
                "That pairing ticket is no longer valid; create a new one on the other machine.",
            ),
            Self::Refused { message, .. } => formatter.write_str(message),
        }
    }
}

impl std::error::Error for InspectionError {}

pub fn parse_live_ticket(value: &str, now: i64) -> anyhow::Result<KantoTicket> {
    let ticket = KantoTicket::from_str(value).map_err(|_| {
        anyhow::anyhow!("That isn't a pairing ticket; copy it again from the other machine.")
    })?;
    anyhow::ensure!(
        ticket.supports_current_protocol(),
        "This pairing ticket is from a different Kanto Bot version; update both machines."
    );
    anyhow::ensure!(
        ticket.expires_at() > now,
        "This pairing ticket has expired; create a new one on the other machine."
    );
    Ok(ticket)
}

pub async fn inspect_ticket(
    client: &BootstrapClient,
    ticket: &KantoTicket,
) -> Result<IrohTicketInspection, InspectionError> {
    let response = client
        .inspect(ticket)
        .await
        .map_err(InspectionError::Exchange)?;
    response_to_inspection(ticket, response)
}

fn response_to_inspection(
    ticket: &KantoTicket,
    response: BootstrapResponse,
) -> Result<IrohTicketInspection, InspectionError> {
    match response {
        BootstrapResponse::Invitation {
            server_name,
            endpoint_id,
            purpose,
            expires_at,
            owner_configured,
        } => {
            if endpoint_id != ticket.endpoint_id().to_string()
                || expires_at != ticket.expires_at()
                || owner_configured != (purpose == InvitationPurpose::PairDevice)
            {
                return Err(InspectionError::Exchange(ExchangeError::InvalidResponse));
            }
            Ok(IrohTicketInspection {
                server_name,
                endpoint_fingerprint: fingerprint(&endpoint_id),
                endpoint_id,
                purpose: purpose.as_str().into(),
                expires_at,
                owner_configured,
            })
        }
        BootstrapResponse::Error { code, message } => {
            Err(InspectionError::Refused { code, message })
        }
        _ => Err(InspectionError::Exchange(ExchangeError::InvalidResponse)),
    }
}

pub fn response_error(response: BootstrapResponse) -> anyhow::Error {
    match response {
        BootstrapResponse::Error { message, .. } => anyhow::anyhow!(message),
        _ => anyhow::anyhow!("The server returned an unexpected bootstrap response."),
    }
}

/// Display only, never endpoint authentication proof.
pub fn fingerprint(endpoint_id: &str) -> String {
    let compact = endpoint_id
        .chars()
        .filter(|value| *value != '-')
        .collect::<String>();
    let prefix = compact.get(..8).unwrap_or(&compact);
    let suffix_start = compact.len().saturating_sub(8);
    format!("{prefix}…{}", &compact[suffix_start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket() -> KantoTicket {
        KantoTicket::generate(
            crate::EndpointAddr::new(crate::SecretKey::generate().public()),
            100,
        )
    }

    #[tokio::test]
    async fn withheld_bootstrap_response_has_the_friendly_offline_message() {
        #[derive(Clone)]
        struct Silent;
        impl crate::BootstrapService for Silent {
            async fn check_invitation(&self, _: &[u8; 16], _: &[u8; 32]) -> bool {
                true
            }

            async fn handle(
                &self,
                _: crate::EndpointId,
                _: crate::BootstrapRequest,
            ) -> BootstrapResponse {
                std::future::pending().await
            }
        }
        let server = crate::tests::bind_bootstrap(Silent).await.unwrap();
        let client = BootstrapClient::bind(crate::SecretKey::generate(), crate::NetworkMode::Local)
            .await
            .unwrap();
        let ticket = KantoTicket::generate(server.endpoint_addr(), i64::MAX);
        let error = inspect_ticket(&client, &ticket).await.unwrap_err();
        assert!(matches!(
            error,
            InspectionError::Exchange(ExchangeError::Unreachable)
        ));
        assert_eq!(error.to_string(), crate::UNREACHABLE);
        client.close().await;
        server.shutdown().await.unwrap();
    }

    #[test]
    fn live_ticket_rejects_expiry_at_the_boundary_and_invalid_input() {
        let ticket = ticket().to_string();
        assert!(parse_live_ticket(&ticket, 99).is_ok());
        assert!(parse_live_ticket(&ticket, 100).is_err());
        assert!(parse_live_ticket(&ticket, 101).is_err());
        assert!(parse_live_ticket("not a ticket", 1)
            .unwrap_err()
            .to_string()
            .contains("isn't a pairing ticket"));
    }

    #[test]
    fn inspection_checks_ticket_and_rejects_claim_or_error_responses() {
        use InvitationPurpose::{BootstrapOwner, PairDevice};

        let ticket = ticket();
        let endpoint_id = ticket.endpoint_id().to_string();
        let other_endpoint = crate::SecretKey::generate().public().to_string();
        let response = |endpoint_id: &str, purpose, expires_at, owner_configured| {
            BootstrapResponse::Invitation {
                server_name: "Remote".into(),
                endpoint_id: endpoint_id.into(),
                purpose,
                expires_at,
                owner_configured,
            }
        };

        for (purpose, configured) in [(BootstrapOwner, false), (PairDevice, true)] {
            let inspected =
                response_to_inspection(&ticket, response(&endpoint_id, purpose, 100, configured))
                    .unwrap();
            assert_eq!(inspected.endpoint_id, endpoint_id);
            assert_eq!(inspected.purpose, purpose.as_str());
            assert_eq!(inspected.expires_at, 100);
            assert_eq!(inspected.owner_configured, configured);
        }
        for invalid in [
            response(&other_endpoint, BootstrapOwner, 100, false),
            response(&endpoint_id, BootstrapOwner, 99, false),
            response(&endpoint_id, BootstrapOwner, 100, true),
            response(&endpoint_id, PairDevice, 100, false),
        ] {
            assert!(matches!(
                response_to_inspection(&ticket, invalid),
                Err(InspectionError::Exchange(ExchangeError::InvalidResponse))
            ));
        }
        assert!(response_to_inspection(
            &ticket,
            BootstrapResponse::Claimed {
                server_name: "Remote".into(),
                endpoint_id: ticket.endpoint_id().to_string(),
                device_id: "device".into(),
                user_id: "user".into(),
                role: "admin".into(),
            },
        )
        .is_err());
        let error = response_to_inspection(
            &ticket,
            BootstrapResponse::error("invitation_invalid", "expired"),
        )
        .unwrap_err();
        assert!(matches!(
            &error,
            InspectionError::Refused { code, .. } if code == "invitation_invalid"
        ));
        assert!(error.to_string().contains("create a new one"));
    }
}
