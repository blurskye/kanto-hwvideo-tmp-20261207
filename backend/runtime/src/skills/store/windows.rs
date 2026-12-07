//! Installing and changing skills on Windows. Skills are listed and read here;
//! every change refuses until skill folders can be written without following
//! a link.
use super::Locations;
use anyhow::bail;
use kanto_contracts::skills::{SkillPreview, SkillScope};

const UNAVAILABLE: &str = "Installing and changing skills is not available on this system yet.";

pub async fn preview(_locations: &Locations, _source: &str) -> anyhow::Result<Vec<SkillPreview>> {
    bail!(UNAVAILABLE)
}

pub async fn install(
    _locations: &Locations,
    _source: &str,
    _name: &str,
    _scope: SkillScope,
    _git_commit: Option<&str>,
    _authorize: impl Fn() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    bail!(UNAVAILABLE)
}

pub async fn update(
    _locations: &Locations,
    _name: &str,
    _scope: SkillScope,
    _authorize: impl Fn() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    bail!(UNAVAILABLE)
}

pub async fn remove(
    _locations: &Locations,
    _name: &str,
    _scope: SkillScope,
    _authorize: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    bail!(UNAVAILABLE)
}

pub async fn transfer(
    _locations: &Locations,
    _name: &str,
    _from: SkillScope,
    _to: SkillScope,
    _remove_original: bool,
    _authorize: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    bail!(UNAVAILABLE)
}
