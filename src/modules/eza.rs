use super::{
    CROSS_PLATFORM, NO_REQUIREMENTS, REPLACE_MAPPING, REQUIRES_BASH, REQUIRES_POWERSHELL,
    REQUIRES_ZSH,
};
use crate::model::{EmbeddedAsset, PackageManager, Platform, Target};
use crate::registry::{MappingSpec, ModuleSpec, Package, PackageSource};

const EZA_PACKAGES: &[Package] = &[Package {
    id: "eza",
    command: Some("eza"),
    sources: &[
        PackageSource {
            manager: PackageManager::Apt,
            name: "eza",
        },
        PackageSource {
            manager: PackageManager::Dnf,
            name: "eza",
        },
        PackageSource {
            manager: PackageManager::Pacman,
            name: "eza",
        },
        PackageSource {
            manager: PackageManager::Brew,
            name: "eza",
        },
        PackageSource {
            manager: PackageManager::Mise,
            name: "eza",
        },
        PackageSource {
            manager: PackageManager::Winget,
            name: "eza-community.eza",
        },
        PackageSource {
            manager: PackageManager::Scoop,
            name: "eza",
        },
    ],
}];

const EZA_UNIX_ASSET: EmbeddedAsset = EmbeddedAsset::new(
    "eza/aliases.sh",
    include_bytes!("../../modules/eza/aliases.sh"),
);
const EZA_POWERSHELL_ASSET: EmbeddedAsset = EmbeddedAsset::new(
    "eza/powershell/50-eza.ps1",
    include_bytes!("../../modules/eza/powershell/50-eza.ps1"),
);

const EZA_MAPPINGS: &[MappingSpec] = &[
    MappingSpec {
        platform: Platform::Linux,
        asset: EZA_UNIX_ASSET,
        target: Target::Home(".config/bashrc.d/50-eza.bash"),
        requires: REQUIRES_BASH,
        behavior: REPLACE_MAPPING,
    },
    MappingSpec {
        platform: Platform::Linux,
        asset: EZA_UNIX_ASSET,
        target: Target::Home(".config/zshrc.d/50-eza.zsh"),
        requires: REQUIRES_ZSH,
        behavior: REPLACE_MAPPING,
    },
    MappingSpec {
        platform: Platform::Windows,
        asset: EZA_POWERSHELL_ASSET,
        target: Target::ProfileSibling("Profile.d/50-eza.ps1"),
        requires: REQUIRES_POWERSHELL,
        behavior: REPLACE_MAPPING,
    },
];

pub const SPEC: ModuleSpec = ModuleSpec {
    id: "eza",
    description: "eza directory listings and shell aliases",
    platforms: CROSS_PLATFORM,
    default_selected: false,
    provides: None,
    requires: NO_REQUIREMENTS,
    packages: EZA_PACKAGES,
    mappings: EZA_MAPPINGS,
    setup: None,
    secret_request: None,
    secret_bundle: None,
};
