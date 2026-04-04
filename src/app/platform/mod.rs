#[cfg(target_os = "macos")]
mod macos;

use crate::app::assets::{MissingAsset, RequiredAsset};
use crate::app::config::StartupConfig;
use anyhow::Result;

#[cfg(target_os = "macos")]
pub use macos::{install_macos_menu, set_dock_icon, show_error_alert};

#[cfg(target_os = "macos")]
pub fn startup_config_dialog_callback()
-> Option<fn(&StartupConfig) -> Result<Option<StartupConfig>>> {
    Some(macos::show_startup_config_dialog)
}

#[cfg(target_os = "macos")]
pub fn asset_download_window_callback()
-> Option<fn(&[MissingAsset], &[RequiredAsset], Option<&str>) -> Result<Option<Vec<RequiredAsset>>>>
{
    Some(macos::show_asset_download_window)
}

#[cfg(not(target_os = "macos"))]
pub struct MacMenu;

#[cfg(not(target_os = "macos"))]
pub fn install_macos_menu() -> Result<MacMenu> {
    Ok(MacMenu)
}

#[cfg(not(target_os = "macos"))]
pub fn set_dock_icon() {}

#[cfg(not(target_os = "macos"))]
pub fn show_error_alert(title: &str, message: &str) {
    eprintln!("{title}: {message}");
}

#[cfg(not(target_os = "macos"))]
pub fn startup_config_dialog_callback()
-> Option<fn(&StartupConfig) -> Result<Option<StartupConfig>>> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn asset_download_window_callback()
-> Option<fn(&[MissingAsset], &[RequiredAsset], Option<&str>) -> Result<Option<Vec<RequiredAsset>>>>
{
    None
}
