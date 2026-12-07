//! `kanto machines`: this computer's list of paired machines. Listing and
//! removing only touch the local pairing records; pairing talks to the other
//! machine through the same client code the desktop and Android apps use.
use super::run_output::one_line;
use crate::cli::MachineCommand;
use kanto_client::machines_client;
use kanto_contracts::machines::{ClaimRemoteOwnerRequest, RemoteServerProfile, SavedMachine};
use std::io::{IsTerminal, Read, Write};

/// What a first pairing calls this computer when `--name` is not given.
const DEFAULT_DEVICE_NAME: &str = "Terminal";

pub(super) async fn run(
    command: Option<MachineCommand>,
    input: &mut impl Read,
    output: &mut impl Write,
    error: &mut impl Write,
) -> anyhow::Result<()> {
    match command.unwrap_or(MachineCommand::List) {
        MachineCommand::List => list(&machines_client::list_machines()?, output),
        MachineCommand::Pair { ticket, name } => pair(ticket, name, input, output, error).await,
        MachineCommand::Remove { target } => remove(&target, output),
    }
}

fn list(machines: &[SavedMachine], output: &mut impl Write) -> anyhow::Result<()> {
    if machines.is_empty() {
        writeln!(
            output,
            "No paired machines yet; pair one with `kanto machines pair`."
        )?;
    }
    for saved in machines {
        writeln!(
            output,
            "{} · {}",
            one_line(&saved.profile.label, usize::MAX),
            one_line(&saved.profile.id, usize::MAX)
        )?;
    }
    Ok(())
}

async fn pair(
    ticket: Option<String>,
    name: Option<String>,
    input: &mut impl Read,
    output: &mut impl Write,
    error: &mut impl Write,
) -> anyhow::Result<()> {
    let ticket = match ticket {
        Some(ticket) => ticket,
        None => {
            write!(error, "Pairing ticket: ")?;
            error.flush()?;
            read_line(input)?
        }
    };
    let ticket = ticket.trim().to_owned();
    anyhow::ensure!(
        !ticket.is_empty(),
        "Paste the ticket from the other machine's Settings > Access & devices > Pair a device."
    );
    let device_name = name.unwrap_or_else(|| DEFAULT_DEVICE_NAME.to_owned());
    let found = machines_client::inspect_ticket(&ticket).await?;
    let server_name = one_line(&found.server_name, usize::MAX);
    let fingerprint = one_line(&found.endpoint_fingerprint, usize::MAX);
    writeln!(error, "Found {server_name} ({fingerprint}).")?;
    // A brand-new machine has no administrator yet: this pairing creates one,
    // exactly as the desktop and Android apps do.
    let profile = if found.purpose == "bootstrap_owner" && !found.owner_configured {
        anyhow::ensure!(
            std::io::stdin().is_terminal(),
            "{server_name} has no administrator yet; run this in a terminal to create one."
        );
        writeln!(
            error,
            "{server_name} has no administrator yet. Create one to pair."
        )?;
        write!(error, "Administrator username: ")?;
        error.flush()?;
        let username = read_line(input)?.trim().to_owned();
        anyhow::ensure!(
            username.chars().count() >= 2,
            "The username needs at least 2 characters."
        );
        let password = crate::connection::read_password(error)?;
        writeln!(error)?;
        anyhow::ensure!(
            password.chars().count() >= 10,
            "The password needs at least 10 characters."
        );
        machines_client::claim_owner(ClaimRemoteOwnerRequest {
            ticket,
            username,
            password,
            device_name,
        })
        .await?
    } else {
        machines_client::pair_device(&ticket, device_name).await?
    };
    print_pairing(&profile, output)
}

fn print_pairing(profile: &RemoteServerProfile, output: &mut impl Write) -> anyhow::Result<()> {
    writeln!(
        output,
        "Paired with {}.",
        one_line(&profile.label, usize::MAX)
    )?;
    if profile.id.starts_with("srv_")
        && profile
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        writeln!(
            output,
            "Run commands there with --machine {}, or press Alt+M in the terminal app.",
            profile.id
        )?;
    }
    Ok(())
}

fn remove(choice: &str, output: &mut impl Write) -> anyhow::Result<()> {
    let saved = crate::connection::find_paired(choice)?;
    machines_client::forget(&saved.profile.id)?;
    let label = one_line(&saved.profile.label, usize::MAX);
    writeln!(
        output,
        "Removed {label} from this computer; to revoke its access too, remove this computer in {label}'s Settings > Access & devices."
    )?;
    Ok(())
}

/// One line without reading past it, so a later prompt still gets its input.
fn read_line(input: &mut impl Read) -> anyhow::Result<String> {
    let mut line = Vec::new();
    let mut byte = [0_u8; 1];
    while input.read(&mut byte)? == 1 && byte[0] != b'\n' {
        anyhow::ensure!(line.len() < 16 * 1024, "That line is too long.");
        line.push(byte[0]);
    }
    Ok(String::from_utf8(line)?.trim_end_matches('\r').to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_names_each_machine_and_its_id() {
        let mut output = Vec::new();
        list(&[], &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "No paired machines yet; pair one with `kanto machines pair`.\n"
        );
        let saved = SavedMachine {
            profile: RemoteServerProfile {
                id: "srv_a".into(),
                label: "Build box".into(),
                endpoint_id: "endpoint".into(),
                endpoint_fingerprint: "end…oint".into(),
                device_id: "device".into(),
                user_id: "owner".into(),
                role: "admin".into(),
            },
            is_default: true,
        };
        let mut output = Vec::new();
        list(&[saved], &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), "Build box · srv_a\n");
    }

    #[test]
    fn pairing_command_uses_the_local_id_not_the_display_name() {
        let profile = RemoteServerProfile {
            id: "srv_a-b".into(),
            label: "Build box & tools".into(),
            endpoint_id: "endpoint".into(),
            endpoint_fingerprint: "end…oint".into(),
            device_id: "device".into(),
            user_id: "owner".into(),
            role: "admin".into(),
        };
        let mut output = Vec::new();
        print_pairing(&profile, &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "Paired with Build box & tools.\nRun commands there with --machine srv_a-b, or press Alt+M in the terminal app.\n"
        );
    }

    #[test]
    fn prompts_read_one_line_at_a_time() {
        let mut input: &[u8] = b"ticket-text\r\nowner\n";
        assert_eq!(read_line(&mut input).unwrap(), "ticket-text");
        assert_eq!(read_line(&mut input).unwrap(), "owner");
        assert_eq!(read_line(&mut input).unwrap(), "");
    }

    #[tokio::test]
    async fn an_empty_or_broken_ticket_is_refused_in_one_sentence() {
        let (mut output, mut error) = (Vec::new(), Vec::new());
        let mut input: &[u8] = b"\n";
        let empty = pair(None, None, &mut input, &mut output, &mut error)
            .await
            .unwrap_err();
        assert_eq!(
            empty.to_string(),
            "Paste the ticket from the other machine's Settings > Access & devices > Pair a device."
        );
        let broken = pair(
            Some("not a ticket".into()),
            None,
            &mut input,
            &mut output,
            &mut error,
        )
        .await
        .unwrap_err();
        assert_eq!(
            broken.to_string(),
            "That isn't a pairing ticket; copy it again from the other machine."
        );
        assert!(output.is_empty());
    }
}
