#![allow(unexpected_cfgs)]

mod app;
mod hardware;
mod machine;

pub use hardware::{
    acia, audio, bus, cpu, crtc, disc, display, keyboard, memory, renderer, serial_ula, sheila,
    sn76489, tape, teletext, via, video_ula,
};

use anyhow::{Context, Result};
use app::assets::required_rom_assets_present_locally;
#[cfg(test)]
use app::assets::{
    REQUIRED_DISC_ASSETS, REQUIRED_ROM_ASSETS, default_sample_disc_asset, preferred_asset_path,
    primary_download_url,
};
use app::capture::capture_frame_state;
use app::cli::parse_args;
use app::config::{
    StartupConfig, build_bbc_from_startup_config, load_startup_config,
    normalize_startup_config_paths,
};
use app::emulation::spawn_emulation_thread;
use app::headless::run_headless;
use app::platform::{
    asset_download_window_callback, install_macos_menu, set_dock_icon, show_error_alert,
    startup_config_dialog_callback,
};
use app::ui::runtime::run_gui;

fn main() -> Result<()> {
    env_logger::init();

    let opts = parse_args()?;
    let mut startup_config = load_startup_config(StartupConfig::from_opts(&opts));

    if opts.headless {
        normalize_startup_config_paths(&mut startup_config, required_rom_assets_present_locally());
        let mut bbc = build_bbc_from_startup_config(&startup_config, &opts)?;
        if let Some(path) = opts.tape_path.as_ref() {
            let image = tape::TapeImage::load_uef(path)
                .with_context(|| format!("Failed to load tape {}", path.display()))?;
            eprintln!("Loaded tape: {}", path.display());
            bbc.load_tape(image);
        }
        return run_headless(&mut bbc, &opts);
    }

    run_gui(
        startup_config,
        opts.dump_audio.clone(),
        opts.clone(),
        set_dock_icon,
        install_macos_menu,
        show_error_alert,
        startup_config_dialog_callback(),
        asset_download_window_callback(),
        |bbc, blink_on| capture_frame_state(bbc, blink_on).pixels,
        spawn_emulation_thread,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_rom_assets_have_primary_download_urls() {
        for asset in REQUIRED_ROM_ASSETS {
            assert!(
                primary_download_url(*asset).is_some(),
                "expected ROM asset '{}' to have a download URL",
                asset.filename
            );
        }
    }

    #[test]
    fn default_sample_disc_uses_snapper_asset() {
        let asset = default_sample_disc_asset();
        assert_eq!(asset.filename, "Snapper.ssd");
        let path = preferred_asset_path(asset);
        assert!(
            path.is_file(),
            "default sample disc should exist: {}",
            path.display()
        );
    }

    #[test]
    fn required_disc_assets_match_expected_download_configuration() {
        let snapper = REQUIRED_DISC_ASSETS[0];
        assert_eq!(snapper.filename, "Snapper.ssd");
        assert!(
            primary_download_url(snapper).is_some(),
            "expected a download URL for {}",
            snapper.filename
        );

        for asset in &REQUIRED_DISC_ASSETS[1..] {
            assert!(
                primary_download_url(*asset).is_none(),
                "expected no download URL for {}",
                asset.filename
            );
        }
    }

    #[test]
    fn required_rom_assets_only_mark_startup_roms_as_required() {
        let startup_assets = REQUIRED_ROM_ASSETS
            .iter()
            .filter(|asset| asset.required_for_startup)
            .map(|asset| asset.filename)
            .collect::<Vec<_>>();
        assert_eq!(
            startup_assets,
            vec!["MOS v1.20 [variant 1].rom", "BASIC II [variant 1].rom"]
        );
    }
}
