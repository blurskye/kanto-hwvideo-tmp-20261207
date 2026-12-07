//! Launch the separately installed graphical frontend, not an embedded web server.
pub async fn run() -> anyhow::Result<()> {
    let executable = std::env::current_exe()?;
    let desktop = executable
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Couldn't find the install folder."))?
        .join("kanto-desktop-native");
    anyhow::ensure!(
        desktop.is_file(),
        "Install kanto-desktop-native next to kanto to use --gui."
    );
    let status = tokio::process::Command::new(desktop).status().await?;
    anyhow::ensure!(status.success(), "The desktop app exited with {status}.");
    Ok(())
}
