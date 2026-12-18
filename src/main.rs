//! Studio: a Canva-style design editor built with gpui-kit.
//!
//! Start with a blank page, add shapes, text and freehand drawings, move,
//! resize and rotate them, recolour them, tune their colours, and export the
//! result as SVG. Everything is drawn with GPUI paths, so the page scales
//! cleanly to any zoom level and window size.
//!
//! Layout: scene tree (left) | canvas (centre) | inspector (right). The
//! scene tree is a Godot-style hierarchical node tree with expand/collapse,
//! visibility toggles, rename (F2), and right-click context menus. Text
//! elements use native GPUI text rendering with caret-based editing.
//! Selecting a text node opens a dedicated text-editing inspector with
//! a formatting toolbar:
//! bold/italic/underline/strikethrough, foreground/background colour,
//! font family, text alignment, and clear-formatting.
//!
//! Shortcuts: V select, R shapes, T text, P draw, H hand, Ctrl/Cmd+Z undo,
//! Ctrl/Cmd+Shift+Z redo, Ctrl/Cmd+D duplicate, Ctrl/Cmd+C / V copy / paste,
//! Ctrl/Cmd+A select all, Ctrl/Cmd+G group, Ctrl/Cmd+Shift+G ungroup,
//! F2 rename node, Delete removes, arrow keys nudge, + / - / 0 zoom.
//!
//! Images: import PNG/JPG/WebP/GIF/BMP files as canvas objects, then
//! rotate, flip, recolour, brighten, contrast, crop and round them from
//! the image inspector. Ctrl/Cmd+S saves the whole project (images
//! included) as a portable `.studio` XML file; Ctrl/Cmd+O reopens it.
//! The Export button offers PNG (2× render), JPG and SVG. The inspector
//! has an Export section for either the selected objects or a drawn
//! region of the canvas. Text styling is rich: select a range on the
//! canvas and apply bold, italic, underline, strikethrough and colour
//! to just that range.
//!
//! Effects: gradients can be linear (adjustable angle) or radial, with a
//! "fade" mode that fades to transparent for aurora-style glows; shapes
//! and images can carry a soft drop shadow (colour, blur, offset). New
//! shape presets — Wave, Semicircle and Blob — plus Duotone and Grain
//! image filters cover poster, glassmorphism and portfolio designs.
//! The three panels (scene tree, canvas, inspector) are resizable via
//! and the object tree scrolls and truncates long names,
//! and the inspector uses collapsible sections with segmented controls
//! and steppers instead of raw button grids.
//!
//! Cargo.toml — verified dependency set (see README.md for details):
//!
//!   [dependencies]
//!   gpui-kit = "0.13"                                    # component library
//!   gpui = { package = "gpui-pre", version = "=0.3.16" }  # GPUI backend used by gpui-kit 0.13
//!   image = "0.25"
//!   smallvec = "1"
//!   resvg = "0.45"
//!   rfd = "0.15"
//!   unicode-segmentation = "1"
//!
//! `gpui` must be a direct dependency for `use gpui::…` to resolve, and it
//! must be the exact package gpui-kit 0.13 uses internally — on crates.io
//! that package is published as `gpui-pre` (lib name `gpui`), hence the
//! `package = "gpui-pre"` rename.

mod editor;
mod perf_kit;
mod perf_runtime;
mod text_editor;

fn main() {
    editor::run();
}
