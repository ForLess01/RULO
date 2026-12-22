use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};
use rulo_agents::AgentKind;
use std::collections::HashMap;

pub const ICON_ATLAS_SIZE: usize = 704;
const ICON_CELL_PX: u32 = 64;

macro_rules! line_icons {
    ($($name:ident $file:literal),* $(,)?) => {
        /// Outline icons that always take the colour of the text they go with.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum LineIcon { $($name),* }

        const LINE_ICONS: &[(IconId, &[u8])] = &[$((
            IconId::Line(LineIcon::$name),
            include_bytes!(concat!("../assets/icons/", $file, ".svg")),
        )),*];
    };
}

line_icons! {
    ActivePane "active-pane",
    Activity "activity",
    AppWindow "app-window",
    ArrowLeft "arrow-left",
    ArrowRight "arrow-right",
    Bell "bell",
    CheckCircle "check-circle",
    ChevronDown "chevron-down",
    Close "close",
    Columns "columns",
    Contrast "contrast",
    Copy "copy",
    Download "download",
    Droplet "droplet",
    Eraser "eraser",
    FolderPlus "folder-plus",
    Font "font",
    FontSize "font-size",
    Gauge "gauge",
    Gear "gear",
    Hand "hand",
    Keyboard "keyboard",
    Maximize "maximize",
    Message "message",
    Mouse "mouse",
    Music "music",
    Padding "padding",
    Palette "palette",
    PanelBottom "panel-bottom",
    Panes "panes",
    Play "play",
    Pointer "pointer",
    Refresh "refresh",
    Repeat "repeat",
    Reset "reset",
    Search "search",
    Sidebar "sidebar",
    SplitDown "split-horiz",
    SplitRight "split-vert",
    SquarePlus "square-plus",
    SquareX "square-x",
    Target "target",
    TerminalWindow "terminal-window",
    Timer "timer",
    ToEnd "to-end",
    ToStart "to-start",
    TriangleAlert "triangle-alert",
    Volume "sound-on",
    XCircle "x-circle",
    Zap "zap",
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconId {
    Claude,
    Codex,
    Antigravity,
    OpenCode,
    Gemini,
    Shell,
    NewSession,
    Search,
    Sidebar,
    SplitVert,
    SplitHoriz,
    Bell,
    SoundOn,
    SoundOff,
    Phone,
    Archive,
    Copy,
    Folder,
    PathLink,
    OpenExternal,
    Rerun,
    BlockEdit,
    BlockSuccess,
    BlockError,
    GitBranch,
    History,
    ReturnKey,
    ShieldAlert,
    PromptChevron,
    ChevronUp,
    ChevronDown,
    ClearX,
    User,
    FilterAll,
    Hourglass0,
    Hourglass1,
    Hourglass2,
    Hourglass3,
    Walk0,
    Walk1,
    Walk2,
    Walk3,
    Paste,
    SelectAll,
    Eraser,
    Power,
    Close,
    /// Preview of the app-icon variant at this index of `app_icon::VARIANTS`.
    AppIcon(u8),
    Line(LineIcon),
}

impl IconId {
    /// Whether the glyph is a neutral grey or white drawn for dark surfaces, as opposed to a
    /// brand or status colour. The bell, hourglass and walk frames are white artwork that callers
    /// tint with a theme colour (`DrawList::icon_tinted`).
    pub fn is_neutral(self) -> bool {
        !matches!(
            self,
            Self::Claude
                | Self::Antigravity
                | Self::Gemini
                | Self::Bell
                | Self::BlockSuccess
                | Self::BlockError
                | Self::ShieldAlert
                | Self::Hourglass0
                | Self::Hourglass1
                | Self::Hourglass2
                | Self::Hourglass3
                | Self::Walk0
                | Self::Walk1
                | Self::Walk2
                | Self::Walk3
                | Self::Power
                | Self::Close
                | Self::AppIcon(_)
                | Self::Line(_)
        )
    }

    pub fn hourglass_frame(frame: usize) -> Self {
        match frame % 4 {
            0 => Self::Hourglass0,
            1 => Self::Hourglass1,
            2 => Self::Hourglass2,
            _ => Self::Hourglass3,
        }
    }

    pub fn walk_frame(frame: usize) -> Self {
        match frame % 4 {
            0 => Self::Walk0,
            1 => Self::Walk1,
            2 => Self::Walk2,
            _ => Self::Walk3,
        }
    }
    pub fn from_agent(agent: AgentKind) -> Self {
        match agent {
            AgentKind::Claude => Self::Claude,
            AgentKind::Codex => Self::Codex,
            AgentKind::Agy => Self::Antigravity,
            AgentKind::OpenCode => Self::OpenCode,
            AgentKind::Gemini => Self::Gemini,
            AgentKind::Shell => Self::Shell,
        }
    }

    fn all() -> &'static [(IconId, &'static [u8])] {
        &[
            (IconId::Claude, include_bytes!("../assets/icons/claude.svg")),
            (IconId::Codex, include_bytes!("../assets/icons/codex.svg")),
            (
                IconId::Antigravity,
                include_bytes!("../assets/icons/antigravity.svg"),
            ),
            (
                IconId::OpenCode,
                include_bytes!("../assets/icons/opencode.svg"),
            ),
            (IconId::Gemini, include_bytes!("../assets/icons/gemini.svg")),
            (IconId::Shell, include_bytes!("../assets/icons/shell.svg")),
            (
                IconId::NewSession,
                include_bytes!("../assets/icons/new-session.svg"),
            ),
            (IconId::Search, include_bytes!("../assets/icons/search.svg")),
            (
                IconId::Sidebar,
                include_bytes!("../assets/icons/sidebar.svg"),
            ),
            (
                IconId::SplitVert,
                include_bytes!("../assets/icons/split-vert.svg"),
            ),
            (
                IconId::SplitHoriz,
                include_bytes!("../assets/icons/split-horiz.svg"),
            ),
            (IconId::Bell, include_bytes!("../assets/icons/bell.svg")),
            (
                IconId::SoundOn,
                include_bytes!("../assets/icons/sound-on.svg"),
            ),
            (
                IconId::SoundOff,
                include_bytes!("../assets/icons/sound-off.svg"),
            ),
            (IconId::Phone, include_bytes!("../assets/icons/phone.svg")),
            (
                IconId::Archive,
                include_bytes!("../assets/icons/archive.svg"),
            ),
            (IconId::Copy, include_bytes!("../assets/icons/copy.svg")),
            (IconId::Folder, include_bytes!("../assets/icons/folder.svg")),
            (
                IconId::PathLink,
                include_bytes!("../assets/icons/path-link.svg"),
            ),
            (
                IconId::OpenExternal,
                include_bytes!("../assets/icons/open-external.svg"),
            ),
            (IconId::Rerun, include_bytes!("../assets/icons/rerun.svg")),
            (
                IconId::BlockEdit,
                include_bytes!("../assets/icons/block-edit.svg"),
            ),
            (
                IconId::BlockSuccess,
                include_bytes!("../assets/icons/check-circle.svg"),
            ),
            (
                IconId::BlockError,
                include_bytes!("../assets/icons/x-circle.svg"),
            ),
            (
                IconId::GitBranch,
                include_bytes!("../assets/icons/git-branch.svg"),
            ),
            (
                IconId::History,
                include_bytes!("../assets/icons/history.svg"),
            ),
            (
                IconId::ReturnKey,
                include_bytes!("../assets/icons/corner-down-left.svg"),
            ),
            (
                IconId::ShieldAlert,
                include_bytes!("../assets/icons/shield-alert.svg"),
            ),
            (
                IconId::PromptChevron,
                include_bytes!("../assets/icons/chevron-right.svg"),
            ),
            (
                IconId::ChevronUp,
                include_bytes!("../assets/icons/chevron-up.svg"),
            ),
            (
                IconId::ChevronDown,
                include_bytes!("../assets/icons/chevron-down.svg"),
            ),
            (
                IconId::ClearX,
                include_bytes!("../assets/icons/x-close.svg"),
            ),
            (IconId::User, include_bytes!("../assets/icons/user.svg")),
            (
                IconId::FilterAll,
                include_bytes!("../assets/icons/filter-all.svg"),
            ),
            (
                IconId::Hourglass0,
                include_bytes!("../assets/icons/hourglass-0.svg"),
            ),
            (
                IconId::Hourglass1,
                include_bytes!("../assets/icons/hourglass-1.svg"),
            ),
            (
                IconId::Hourglass2,
                include_bytes!("../assets/icons/hourglass-2.svg"),
            ),
            (
                IconId::Hourglass3,
                include_bytes!("../assets/icons/hourglass-3.svg"),
            ),
            (IconId::Walk0, include_bytes!("../assets/icons/walk-0.svg")),
            (IconId::Walk1, include_bytes!("../assets/icons/walk-1.svg")),
            (IconId::Walk2, include_bytes!("../assets/icons/walk-2.svg")),
            (IconId::Walk3, include_bytes!("../assets/icons/walk-3.svg")),
            (
                IconId::Paste,
                include_bytes!("../assets/icons/clipboard.svg"),
            ),
            (
                IconId::SelectAll,
                include_bytes!("../assets/icons/select-all.svg"),
            ),
            (IconId::Eraser, include_bytes!("../assets/icons/eraser.svg")),
            (IconId::Power, include_bytes!("../assets/icons/power.svg")),
            (IconId::Close, include_bytes!("../assets/icons/close.svg")),
        ]
    }
}

/// Every icon of the atlas, in the order of its cells.
fn atlas_entries() -> Vec<(IconId, &'static [u8])> {
    let app_icons = crate::app_icon::VARIANTS
        .iter()
        .enumerate()
        .map(|(i, v)| (IconId::AppIcon(i as u8), v.svg.as_bytes()));
    let line = LINE_ICONS.iter().copied();
    let all = IconId::all().iter().copied();
    all.chain(app_icons).chain(line).collect()
}

#[derive(Debug, Clone, Copy)]
pub struct IconUv {
    pub u: f32,
    pub v: f32,
    pub w: f32,
    pub h: f32,
}

pub struct IconAtlas {
    pixels: Vec<u8>,
    uvs: HashMap<IconId, IconUv>,
}

impl IconAtlas {
    pub fn build() -> Self {
        let mut pixels = vec![0u8; ICON_ATLAS_SIZE * ICON_ATLAS_SIZE * 4];
        let mut uvs = HashMap::new();
        let cols = (ICON_ATLAS_SIZE as u32) / ICON_CELL_PX;
        let opts = Options::default();

        let entries = atlas_entries();
        assert!(entries.len() <= (cols * cols) as usize);
        for (idx, (id, svg_bytes)) in entries.into_iter().enumerate() {
            let cell_col = (idx as u32) % cols;
            let cell_row = (idx as u32) / cols;
            let dst_x = (cell_col * ICON_CELL_PX) as usize;
            let dst_y = (cell_row * ICON_CELL_PX) as usize;

            if let Ok(tree) = Tree::from_data(svg_bytes, &opts) {
                let sz = tree.size();
                if sz.width() > 0.0 && sz.height() > 0.0 {
                    if let Some(mut pixmap) = Pixmap::new(ICON_CELL_PX, ICON_CELL_PX) {
                        // Leave 4px padding inside 64x64 cell to prevent bilinear bleed
                        let pad = 4.0f32;
                        let avail = ICON_CELL_PX as f32 - pad * 2.0;
                        let scale = (avail / sz.width()).min(avail / sz.height());
                        let draw_w = sz.width() * scale;
                        let draw_h = sz.height() * scale;
                        let tx = (ICON_CELL_PX as f32 - draw_w) * 0.5;
                        let ty = (ICON_CELL_PX as f32 - draw_h) * 0.5;

                        let transform = Transform::from_scale(scale, scale).post_translate(tx, ty);
                        resvg::render(&tree, transform, &mut pixmap.as_mut());

                        if matches!(id, IconId::Line(_)) {
                            // White, so that the tint is exactly the colour asked for.
                            for px in pixmap.data_mut().chunks_exact_mut(4) {
                                px.fill(px[3]);
                            }
                        }
                        let src = pixmap.data();
                        for row in 0..ICON_CELL_PX as usize {
                            let src_off = row * (ICON_CELL_PX as usize) * 4;
                            let dst_off = ((dst_y + row) * ICON_ATLAS_SIZE + dst_x) * 4;
                            pixels[dst_off..dst_off + (ICON_CELL_PX as usize) * 4].copy_from_slice(
                                &src[src_off..src_off + (ICON_CELL_PX as usize) * 4],
                            );
                        }
                    }
                }
            } else {
                tracing::warn!("failed to parse embedded SVG icon {:?}", id);
            }

            let inv = 1.0 / ICON_ATLAS_SIZE as f32;
            // Inset UV slightly by 2px inside the 4px padding for crisp edges
            let inset = 2.0f32;
            uvs.insert(
                id,
                IconUv {
                    u: (dst_x as f32 + inset) * inv,
                    v: (dst_y as f32 + inset) * inv,
                    w: (ICON_CELL_PX as f32 - inset * 2.0) * inv,
                    h: (ICON_CELL_PX as f32 - inset * 2.0) * inv,
                },
            );
        }

        Self { pixels, uvs }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Drops the CPU-side RGBA pixel copy after uploading to Metal GPU texture.
    pub fn release_cpu_pixels(&mut self) {
        self.pixels = Vec::new();
    }

    pub fn uv(&self, id: IconId) -> IconUv {
        self.uvs.get(&id).copied().unwrap_or(IconUv {
            u: 0.0,
            v: 0.0,
            w: 0.0,
            h: 0.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_svgs_rasterize_with_visible_pixels() {
        let atlas = IconAtlas::build();
        let cols = (ICON_ATLAS_SIZE as u32) / ICON_CELL_PX;
        for (idx, (id, _)) in atlas_entries().iter().enumerate() {
            let cell_col = (idx as u32) % cols;
            let cell_row = (idx as u32) / cols;
            let ox = (cell_col * ICON_CELL_PX) as usize;
            let oy = (cell_row * ICON_CELL_PX) as usize;
            let mut non_zero_alpha = 0usize;
            for r in 0..ICON_CELL_PX as usize {
                for c in 0..ICON_CELL_PX as usize {
                    let a = atlas.pixels[((oy + r) * ICON_ATLAS_SIZE + (ox + c)) * 4 + 3];
                    if a > 16 {
                        non_zero_alpha += 1;
                    }
                }
            }
            assert!(
                non_zero_alpha > 40,
                "SVG icon {:?} rasterized with too few visible pixels ({})",
                id,
                non_zero_alpha
            );
        }
    }
}
