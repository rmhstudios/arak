//! The graphics layers that turn Direct3D into Metal.

use serde::{Deserialize, Serialize};

use crate::engine::Engine;

/// Apple's Game Porting Toolkit licence, which D3DMetal is under.
pub const APPLE_LICENCE: &str = "apple-gptk-license-2023-08-17";
pub const APPLE_LICENCE_TEXT: &str = include_str!("../data/apple-gptk-license.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Renderer {
    /// Direct3D 10 and 11 straight to Metal. The default.
    Dxmt,
    /// Apple's Direct3D 11 and 12 to Metal. The route for DirectX 12.
    D3dmetal,
    /// Direct3D 9 to 11 through Vulkan and MoltenVK.
    Dxvk,
    /// Direct3D 12 through vkd3d-proton and MoltenVK, on engines that ship it.
    Vkd3d,
    /// Wine's own Direct3D on OpenGL. Slow, but every engine has it.
    Wined3d,
}

/// Whether an engine can run a renderer on this Mac.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    Available,
    NeedsLicence,
    /// Its licence is accepted; it comes with the first game that uses it.
    NeedsDownload,
    NeedsMacOs(u32),
    NotShipped,
}

impl Renderer {
    pub const ALL: [Renderer; 5] = [
        Renderer::Dxmt,
        Renderer::D3dmetal,
        Renderer::Dxvk,
        Renderer::Vkd3d,
        Renderer::Wined3d,
    ];

    /// The folder name engines use, and the name in recipes.
    pub fn id(self) -> &'static str {
        match self {
            Renderer::Dxmt => "dxmt",
            Renderer::D3dmetal => "d3dmetal",
            Renderer::Dxvk => "dxvk",
            Renderer::Vkd3d => "vkd3d",
            Renderer::Wined3d => "wined3d",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Renderer::Dxmt => "DXMT",
            Renderer::D3dmetal => "D3DMetal",
            Renderer::Dxvk => "DXVK",
            Renderer::Vkd3d => "vkd3d-proton",
            Renderer::Wined3d => "WineD3D",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Renderer::Dxmt => "DirectX 10 and 11, straight to Metal",
            Renderer::D3dmetal => "Apple's layer. DirectX 11 and 12",
            Renderer::Dxvk => "DirectX 9 to 11, through Vulkan",
            Renderer::Vkd3d => "DirectX 12, through Vulkan",
            Renderer::Wined3d => "The fallback. Slow but broad",
        }
    }

    pub fn serves_d3d12(self) -> bool {
        matches!(self, Renderer::D3dmetal | Renderer::Vkd3d)
    }

    pub fn availability(self, engine: &Engine, macos: u32) -> Availability {
        if self == Renderer::Wined3d {
            return Availability::Available;
        }
        if !engine.ships(self.id()) {
            return match engine.offers(self.id()) {
                Some(part) if engine.allows(part) => Availability::NeedsDownload,
                Some(_) => Availability::NeedsLicence,
                None => Availability::NotShipped,
            };
        }
        // DXMT's shader library is built for macOS 15 (Metal 3.2); on 14 its
        // shaders are refused and games draw nothing.
        if self == Renderer::Dxmt && macos < 15 {
            return Availability::NeedsMacOs(15);
        }
        if self == Renderer::D3dmetal && !engine.licences.contains(APPLE_LICENCE) {
            return Availability::NeedsLicence;
        }
        Availability::Available
    }

    pub fn is_available(self, engine: &Engine, macos: u32) -> bool {
        self.availability(engine, macos) == Availability::Available
    }

    /// Why this renderer cannot run, as a sentence; `None` when it can.
    pub fn problem(self, engine: &Engine, macos: u32) -> Option<String> {
        match self.availability(engine, macos) {
            Availability::Available | Availability::NeedsDownload => None,
            Availability::NeedsLicence => Some(format!(
                "{} needs you to accept Apple's Game Porting Toolkit licence first (Settings, Engines)",
                self.label()
            )),
            Availability::NeedsMacOs(v) => {
                Some(format!("{} needs macOS {v} or later", self.label()))
            }
            Availability::NotShipped => Some(format!(
                "{} is not part of {}",
                self.label(),
                engine.manifest.display_name
            )),
        }
    }

    /// The best renderer this engine can run, for when a choice cannot stand.
    pub fn fallback(engine: &Engine, macos: u32) -> Renderer {
        [Renderer::Dxmt, Renderer::Dxvk]
            .into_iter()
            .find(|r| r.is_available(engine, macos))
            .unwrap_or(Renderer::Wined3d)
    }

    /// What to suggest after a game failed to start with `self`.
    pub fn next_to_try(self, engine: &Engine, macos: u32) -> Option<Renderer> {
        let order: &[Renderer] = match self {
            Renderer::Dxmt => &[Renderer::D3dmetal, Renderer::Dxvk],
            Renderer::D3dmetal => &[Renderer::Vkd3d, Renderer::Dxmt, Renderer::Dxvk],
            Renderer::Vkd3d => &[Renderer::D3dmetal, Renderer::Dxvk],
            Renderer::Dxvk | Renderer::Wined3d => &[Renderer::Dxmt, Renderer::D3dmetal],
        };
        order.iter().copied().find(|r| {
            matches!(
                r.availability(engine, macos),
                Availability::Available | Availability::NeedsLicence | Availability::NeedsDownload
            )
        })
    }
}
