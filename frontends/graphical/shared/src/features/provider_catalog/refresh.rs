//! Opening the picker may refresh account metadata; push events only read.
use super::StillCurrent;
use crate::features::{connections::Operation, session::OwnerIdentity};
use kanto_contracts::providers::{accounts::*, catalog::AccountCatalog};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
struct Original {
    identity: Option<OwnerIdentity>,
    provider: String,
    account: String,
    receipt_id: String,
}
#[derive(Default)]
pub(super) struct Retained {
    originals: Vec<Original>,
}

pub(super) async fn refresh(
    operation: Operation,
    retained: Rc<RefCell<Retained>>,
    identity: Option<OwnerIdentity>,
    provider: String,
    account: String,
    observe: bool,
    current: StillCurrent,
) -> Option<AccountCatalog> {
    let known: Vec<_> = retained
        .borrow()
        .originals
        .iter()
        .filter(|o| o.identity == identity && o.provider == provider && o.account == account)
        .cloned()
        .collect();
    let mut may_observe = true;
    for original in &known {
        may_observe &= inspect(&operation, &retained, original).await;
    }
    if observe && may_observe && current() {
        observe_account(
            &operation, &retained, identity, &provider, &account, &current,
        )
        .await;
    }
    if !current() {
        return None;
    }
    operation.catalog(provider, account).await.ok()
}

async fn observe_account(
    operation: &Operation,
    retained: &Rc<RefCell<Retained>>,
    identity: Option<OwnerIdentity>,
    provider: &str,
    account: &str,
    current: &StillCurrent,
) -> Option<()> {
    // Read the REAL current account revision without publishing a list or
    // invalidating our captured source. No revision is inferred/defaulted.
    let view = operation
        .account_revision(provider.to_owned(), account.to_owned())
        .await
        .ok()?;
    let revision = view.revision.filter(|r| *r >= 0)?;
    if !view.is_ready() || !current() {
        return None;
    }
    let operation_id = crate::features::connections::new_account_operation_id().ok()?;
    let original = Original {
        identity,
        provider: provider.to_owned(),
        account: account.to_owned(),
        receipt_id: format!("observation-refresh:{operation_id}"),
    };
    let request = RefreshProviderAccountRequest {
        provider_id: provider.to_owned(),
        account_id: account.to_owned(),
        operation_id: operation_id.clone(),
        expected_revision: revision,
    };
    let dispatch = {
        let retained = retained.clone();
        let original = original.clone();
        let current = current.clone();
        move || {
            if !current() {
                return false;
            }
            retained.borrow_mut().originals.push(original);
            true
        }
    };
    match operation.observe_account(request, dispatch).await {
        Ok(ack)
            if ack.operation_id == operation_id
                && ack.revision > revision
                && ack.usage.provider_id == provider
                && ack.usage.account_id == account =>
        {
            retire(retained, &original);
        }
        Err(error) if kanto_client::providers::refresh_was_rejected(&error) => {
            retire(retained, &original);
        }
        _ => {}
    }
    Some(())
}

// Missing or mismatched receipts stay unknown. An exact pending observation
// can be replaced, but only the runtime can end it under the account lock.
async fn inspect(
    operation: &Operation,
    retained: &Rc<RefCell<Retained>>,
    original: &Original,
) -> bool {
    let Ok(receipt) = operation
        .account_operation(original.receipt_id.clone())
        .await
    else {
        return false;
    };
    if receipt.id != original.receipt_id
        || receipt.provider_id != original.provider
        || receipt.account_id.as_deref() != Some(original.account.as_str())
        || receipt.kind != AccountOperationKind::ObservationRefresh
    {
        return false;
    }
    match receipt.status.as_str() {
        "connected" | "failed" => {
            retire(retained, original);
            receipt.status == "failed"
        }
        "outcome_unknown" => true,
        _ => false,
    }
}

fn retire(retained: &Rc<RefCell<Retained>>, original: &Original) {
    retained.borrow_mut().originals.retain(|o| {
        !(o.identity == original.identity
            && o.provider == original.provider
            && o.account == original.account
            && o.receipt_id == original.receipt_id)
    });
}
