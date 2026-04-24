use crate::disc::DiscImage;
use anyhow::{Context, Result};
use std::fs::File;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetKind {
    Rom,
    Disc,
}

#[derive(Clone, Copy, Debug)]
pub struct RequiredAsset {
    pub display_name: &'static str,
    pub filename: &'static str,
    pub kind: AssetKind,
    pub required_for_startup: bool,
    pub repo_fallbacks: &'static [&'static str],
    pub download_urls: &'static [&'static str],
}

#[derive(Clone, Debug)]
pub struct MissingAsset {
    pub required: RequiredAsset,
}

pub const OS_ROM_FILENAME: &str = "MOS v1.20 [variant 1].rom";
pub const BASIC_ROM_FILENAME: &str = "BASIC II [variant 1].rom";
pub const DFS_ROM_FILENAME: &str = "Acorn DFS v2.26 [variant 1] [1770].rom";
pub const GXR_ROM_FILENAME: &str = "Acornsoft Graphics Extension ROM (GXR) v1.20.rom";
pub const TUBE_6502_ROM_FILENAME: &str = "Tube 6502 64k v1.10.rom";
pub const TUBE_Z80_ROM_FILENAME: &str = "Acorn Tube Z80 64K v1.20 [variant 1].rom";
const FORTH_ROM_FILENAME: &str = "Forth.rom";
const OPTIONAL_DOWNLOAD_FILENAMES: &[&str] = &[
    DFS_ROM_FILENAME,
    GXR_ROM_FILENAME,
    TUBE_6502_ROM_FILENAME,
    TUBE_Z80_ROM_FILENAME,
    FORTH_ROM_FILENAME,
    "Snapper.ssd",
];

pub const REQUIRED_ROM_ASSETS: &[RequiredAsset] = &[
    RequiredAsset {
        display_name: "Acorn MOS 1.20",
        filename: OS_ROM_FILENAME,
        kind: AssetKind::Rom,
        required_for_startup: true,
        repo_fallbacks: &[],
        download_urls: &[
            "http://bbc.nvg.org/rom/Acorn/os/OS-1.2.rom",
            "http://www.stairwaytohell.com/roms/Os12.zip",
        ],
    },
    RequiredAsset {
        display_name: "BBC BASIC II",
        filename: BASIC_ROM_FILENAME,
        kind: AssetKind::Rom,
        required_for_startup: true,
        repo_fallbacks: &[],
        download_urls: &[
            "http://bbc.nvg.org/rom/Acorn/lang/BASIC2.rom",
            "http://www.stairwaytohell.com/roms/Basic2.zip",
        ],
    },
    RequiredAsset {
        display_name: "Acorn DFS 2.26",
        filename: DFS_ROM_FILENAME,
        kind: AssetKind::Rom,
        required_for_startup: false,
        repo_fallbacks: &[],
        download_urls: &[
            "http://bbc.nvg.org/rom/Acorn/fs/DFS-2.26.rom",
            "http://www.stairwaytohell.com/roms/DFS-2.26.zip",
        ],
    },
    RequiredAsset {
        display_name: "Acorn GXR 1.20",
        filename: GXR_ROM_FILENAME,
        kind: AssetKind::Rom,
        required_for_startup: false,
        repo_fallbacks: &[],
        download_urls: &[
            "http://bbc.nvg.org/rom/Acorn/lang/GraphicsExtensionROM-1.2RCML8.rom",
            "https://tobylobster.github.io/rom_library/media/268/Acornsoft%20Graphics%20Extension%20ROM%20(GXR)%20v1.20.rom",
        ],
    },
    RequiredAsset {
        display_name: "Acorn Tube 6502 64K v1.10",
        filename: TUBE_6502_ROM_FILENAME,
        kind: AssetKind::Rom,
        required_for_startup: false,
        repo_fallbacks: &[],
        download_urls: &[
            "https://tobylobster.github.io/rom_library/media/774/Tube%206502%2064k%20v1.10.rom",
        ],
    },
    RequiredAsset {
        display_name: "Acorn Tube Z80 64K v1.20",
        filename: TUBE_Z80_ROM_FILENAME,
        kind: AssetKind::Rom,
        required_for_startup: false,
        repo_fallbacks: &[],
        download_urls: &[
            "https://tobylobster.github.io/rom_library/media/1059/Acorn%20Tube%20Z80%2064K%20v1.20%20%5Bvariant%201%5D.rom",
        ],
    },
    RequiredAsset {
        display_name: "Acorn Forth",
        filename: FORTH_ROM_FILENAME,
        kind: AssetKind::Rom,
        required_for_startup: false,
        repo_fallbacks: &[],
        download_urls: &["http://bbc.nvg.org/rom/Acorn/lang/Forth.rom"],
    },
];

pub const REQUIRED_DISC_ASSETS: &[RequiredAsset] = &[
    RequiredAsset {
        display_name: "Acornsoft Snapper",
        filename: "Snapper.ssd",
        kind: AssetKind::Disc,
        required_for_startup: false,
        repo_fallbacks: &["disks/Acornsoft/Snapper.ssd"],
        download_urls: &["https://www.bbcmicro.co.uk/gameimg/discs/14/Disc001-SnapperV2.ssd"],
    },
    RequiredAsset {
        display_name: "Elite",
        filename: "Elite.ssd",
        kind: AssetKind::Disc,
        required_for_startup: false,
        repo_fallbacks: &["disks/Disc999-EliteA.ssd"],
        download_urls: &[],
    },
    RequiredAsset {
        display_name: "Planetoid",
        filename: "Planetoid.ssd",
        kind: AssetKind::Disc,
        required_for_startup: false,
        repo_fallbacks: &["disks/Acornsoft/Planetoid.ssd"],
        download_urls: &[],
    },
    RequiredAsset {
        display_name: "Super Invaders",
        filename: "Super Invaders.ssd",
        kind: AssetKind::Disc,
        required_for_startup: false,
        repo_fallbacks: &["disks/Acornsoft/Super Invaders.ssd"],
        download_urls: &[],
    },
];

fn repo_root_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn repo_path(relative: &str) -> PathBuf {
    repo_root_dir().join(relative)
}

pub(crate) fn app_support_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut path = PathBuf::from(home);
    #[cfg(target_os = "macos")]
    {
        path.push("Library");
        path.push("Application Support");
        path.push("Proton");
    }
    #[cfg(not(target_os = "macos"))]
    {
        path.push(".config");
        path.push("proton");
    }
    Some(path)
}

pub fn debug_dir() -> PathBuf {
    app_support_dir()
        .map(|path| path.join("debug"))
        .unwrap_or_else(|| std::env::temp_dir().join("acorn-proton-debug"))
}

fn documents_asset_root_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut path = PathBuf::from(home);
    path.push("Documents");
    path.push("Acorn Proton");
    Some(path)
}

fn asset_root_dir() -> PathBuf {
    documents_asset_root_dir().unwrap_or_else(|| repo_root_dir().join(".proton-assets"))
}

fn managed_roms_dir() -> PathBuf {
    asset_root_dir().join("roms")
}

fn managed_discs_dir() -> PathBuf {
    asset_root_dir().join("disks")
}

pub fn managed_asset_path(asset: RequiredAsset) -> PathBuf {
    match asset.kind {
        AssetKind::Rom => managed_roms_dir().join(asset.filename),
        AssetKind::Disc => managed_discs_dir().join(asset.filename),
    }
}

fn locate_managed_asset(asset: RequiredAsset) -> Option<PathBuf> {
    let managed = managed_asset_path(asset);
    managed.is_file().then_some(managed)
}

pub fn locate_asset(asset: RequiredAsset) -> Option<PathBuf> {
    if let Some(managed) = locate_managed_asset(asset) {
        return Some(managed);
    }
    asset
        .repo_fallbacks
        .iter()
        .map(|path| repo_path(path))
        .find(|path| path.is_file())
}

pub fn preferred_asset_path(asset: RequiredAsset) -> PathBuf {
    locate_asset(asset).unwrap_or_else(|| managed_asset_path(asset))
}

pub fn required_rom_asset(filename: &str) -> RequiredAsset {
    REQUIRED_ROM_ASSETS
        .iter()
        .copied()
        .find(|asset| asset.filename == filename)
        .expect("missing required ROM asset")
}

pub fn default_sample_disc_asset() -> RequiredAsset {
    REQUIRED_DISC_ASSETS[0]
}

pub fn default_startup_disc_path(cli_disc_path: Option<PathBuf>) -> PathBuf {
    cli_disc_path.unwrap_or_else(|| preferred_asset_path(default_sample_disc_asset()))
}

pub fn startup_config_path() -> Option<PathBuf> {
    let mut path = app_support_dir()?;
    path.push("startup-config.txt");
    Some(path)
}

pub fn validate_asset_file(asset: RequiredAsset, path: &Path) -> Result<()> {
    match asset.kind {
        AssetKind::Rom => {
            let data = std::fs::read(path)
                .with_context(|| format!("Failed to read ROM '{}'", path.display()))?;
            if data.is_empty() {
                anyhow::bail!("ROM file '{}' is empty", path.display());
            }
        }
        AssetKind::Disc => {
            DiscImage::load(path)
                .with_context(|| format!("Failed to read disc image '{}'", path.display()))?;
        }
    }
    Ok(())
}

pub fn check_required_assets() -> Vec<MissingAsset> {
    REQUIRED_ROM_ASSETS
        .iter()
        .chain(REQUIRED_DISC_ASSETS.iter())
        .copied()
        .filter(|asset| asset.required_for_startup)
        .filter_map(|asset| match locate_asset(asset) {
            Some(path) => match validate_asset_file(asset, &path) {
                Ok(()) => None,
                Err(err) => {
                    eprintln!("Warning: invalid asset '{}': {err:#}", asset.filename);
                    Some(MissingAsset { required: asset })
                }
            },
            None => Some(MissingAsset { required: asset }),
        })
        .collect()
}

fn configured_download_urls(asset: RequiredAsset) -> impl Iterator<Item = &'static str> {
    asset
        .download_urls
        .iter()
        .copied()
        .filter(|url| !url.trim().is_empty())
}

#[cfg(test)]
pub fn primary_download_url(asset: RequiredAsset) -> Option<&'static str> {
    configured_download_urls(asset).next()
}

fn download_referer(url: &str) -> Option<String> {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let slash_index = without_scheme.find('/').unwrap_or(without_scheme.len());
    let host = &without_scheme[..slash_index];
    if host.is_empty() {
        return None;
    }
    let scheme = if url.starts_with("https://") {
        "https://"
    } else {
        "http://"
    };
    Some(format!("{scheme}{host}/"))
}

fn download_asset_to_path(url: &str, destination: &Path) -> Result<()> {
    use reqwest::blocking::Client;
    use reqwest::header::{REFERER, USER_AGENT};
    use std::io::copy;

    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .context("Failed to create HTTP client")?;
    let mut request = client.get(url).header(
        USER_AGENT,
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Proton/1.0 Safari/537.36",
    );
    if let Some(referer) = download_referer(url) {
        request = request.header(REFERER, referer);
    }

    let mut response = request
        .send()
        .with_context(|| format!("Failed to start download from {url}"))?
        .error_for_status()
        .with_context(|| format!("Download request failed for {url}"))?;

    let mut file = File::create(destination).with_context(|| {
        format!(
            "Failed to create temporary file '{}'",
            destination.display()
        )
    })?;
    copy(&mut response, &mut file).with_context(|| {
        format!(
            "Failed to write downloaded data to '{}'",
            destination.display()
        )
    })?;
    Ok(())
}

fn url_is_zip(url: &str) -> bool {
    url.rsplit('?')
        .next()
        .is_some_and(|path| path.to_ascii_lowercase().ends_with(".zip"))
}

fn archive_member_matches_asset(asset: RequiredAsset, entry_name: &str) -> bool {
    let lower = entry_name.to_ascii_lowercase();
    match asset.kind {
        AssetKind::Rom => {
            lower.ends_with(".rom")
                || lower.ends_with(".bin")
                || lower.ends_with(".ic")
                || lower.ends_with(".raw")
        }
        AssetKind::Disc => {
            lower.ends_with(".ssd") || lower.ends_with(".dsd") || lower.ends_with(".adl")
        }
    }
}

fn extract_downloaded_asset(
    asset: RequiredAsset,
    archive_path: &Path,
    destination: &Path,
) -> Result<()> {
    use std::io::copy;
    use zip::ZipArchive;

    let archive_file = File::open(archive_path).with_context(|| {
        format!(
            "Failed to open downloaded archive '{}'",
            archive_path.display()
        )
    })?;
    let mut archive = ZipArchive::new(archive_file)
        .with_context(|| format!("Failed to read zip archive '{}'", archive_path.display()))?;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).with_context(|| {
            format!(
                "Failed to read zip entry {index} from '{}'",
                archive_path.display()
            )
        })?;
        if entry.is_dir() || !archive_member_matches_asset(asset, entry.name()) {
            continue;
        }

        let mut output = File::create(destination).with_context(|| {
            format!(
                "Failed to create extracted asset '{}'",
                destination.display()
            )
        })?;
        copy(&mut entry, &mut output).with_context(|| {
            format!(
                "Failed to extract '{}' from '{}'",
                entry.name(),
                archive_path.display()
            )
        })?;
        return Ok(());
    }

    anyhow::bail!(
        "No matching asset file was found inside '{}'",
        archive_path.display()
    )
}

pub fn download_assets(assets: &[RequiredAsset]) -> Result<()> {
    for asset in assets {
        let urls = configured_download_urls(*asset).collect::<Vec<_>>();
        if urls.is_empty() {
            anyhow::bail!(
                "No download URL has been configured yet for {}",
                asset.display_name
            );
        }

        let destination = managed_asset_path(*asset);
        let parent = destination
            .parent()
            .context("Asset destination had no parent directory")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create asset directory '{}'", parent.display()))?;

        let mut last_error = None;
        for url in urls {
            let temp_name = format!("proton-download-{}-{}", std::process::id(), asset.filename);
            let temp_path = std::env::temp_dir().join(temp_name);
            let extracted_path = std::env::temp_dir().join(format!(
                "proton-extracted-{}-{}",
                std::process::id(),
                asset.filename
            ));

            let install_result = (|| -> Result<()> {
                download_asset_to_path(url, &temp_path).with_context(|| {
                    format!("Download failed for {} from {}", asset.display_name, url)
                })?;

                let downloaded_payload = if url_is_zip(url) {
                    let _ = std::fs::remove_file(&extracted_path);
                    extract_downloaded_asset(*asset, &temp_path, &extracted_path)?;
                    &extracted_path
                } else {
                    &temp_path
                };

                validate_asset_file(*asset, downloaded_payload)?;
                std::fs::rename(downloaded_payload, &destination).or_else(|_| {
                    std::fs::copy(downloaded_payload, &destination)
                        .map(|_| ())
                        .with_context(|| {
                            format!(
                                "Failed to copy '{}' to '{}'",
                                downloaded_payload.display(),
                                destination.display()
                            )
                        })
                })?;
                Ok(())
            })();

            let _ = std::fs::remove_file(&temp_path);
            let _ = std::fs::remove_file(&extracted_path);

            match install_result {
                Ok(()) => {
                    last_error = None;
                    break;
                }
                Err(err) => {
                    last_error = Some(err);
                }
            }
        }

        if let Some(err) = last_error {
            return Err(err).with_context(|| {
                format!("All download sources failed for {}", asset.display_name)
            });
        }
    }

    Ok(())
}

pub fn optional_download_assets() -> Vec<RequiredAsset> {
    REQUIRED_ROM_ASSETS
        .iter()
        .chain(REQUIRED_DISC_ASSETS.iter())
        .copied()
        .filter(|asset| OPTIONAL_DOWNLOAD_FILENAMES.contains(&asset.filename))
        .filter(|asset| locate_managed_asset(*asset).is_none())
        .filter(|asset| configured_download_urls(*asset).next().is_some())
        .collect()
}

pub fn required_rom_assets_present_locally() -> bool {
    REQUIRED_ROM_ASSETS.iter().copied().all(|asset| {
        locate_managed_asset(asset)
            .as_ref()
            .is_some_and(|path| validate_asset_file(asset, path).is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::{
        AssetKind, OPTIONAL_DOWNLOAD_FILENAMES, RequiredAsset, TUBE_6502_ROM_FILENAME, debug_dir,
        managed_asset_path, primary_download_url, required_rom_asset,
    };

    #[test]
    fn managed_rom_assets_default_to_documents_acorn_proton() {
        let path = managed_asset_path(required_rom_asset(super::OS_ROM_FILENAME));
        assert!(
            path.ends_with("Documents/Acorn Proton/roms/MOS v1.20 [variant 1].rom"),
            "unexpected managed ROM path: {}",
            path.display()
        );
    }

    #[test]
    fn managed_disc_assets_default_to_documents_acorn_proton() {
        let asset = RequiredAsset {
            display_name: "Test Disc",
            filename: "Test.ssd",
            kind: AssetKind::Disc,
            required_for_startup: false,
            repo_fallbacks: &[],
            download_urls: &[],
        };
        let path = managed_asset_path(asset);
        assert!(
            path.ends_with("Documents/Acorn Proton/disks/Test.ssd"),
            "unexpected managed disc path: {}",
            path.display()
        );
    }

    #[test]
    fn debug_dir_defaults_to_user_owned_location() {
        let path = debug_dir();
        assert!(
            path.ends_with("Library/Application Support/Proton/debug")
                || path.ends_with("acorn-proton-debug"),
            "unexpected debug path: {}",
            path.display()
        );
    }

    #[test]
    fn tube_6502_rom_is_exposed_as_optional_download() {
        let asset = required_rom_asset(TUBE_6502_ROM_FILENAME);
        assert!(!asset.required_for_startup);
        assert_eq!(
            primary_download_url(asset),
            Some(
                "https://tobylobster.github.io/rom_library/media/774/Tube%206502%2064k%20v1.10.rom"
            )
        );
        assert!(OPTIONAL_DOWNLOAD_FILENAMES.contains(&asset.filename));
    }
}
