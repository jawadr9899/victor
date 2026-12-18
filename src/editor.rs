use super::{perf_kit, perf_runtime, text_editor};
use ::gpui::{
    Bounds, ExternalPaths, ImageSource, ObjectFit, Pixels, RenderImage, StyledImage, WindowBounds,
    WindowOptions, deferred, img, px, size,
};
use gpui_kit::component::Icon;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use image::{DynamicImage, Frame, RgbaImage};
use smallvec::SmallVec;
use std::cell::Cell;
use std::collections::HashSet;
use std::f32::consts::{PI, TAU};
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

macro_rules! on_click {
    ($cx:expr, |$e:ident| $body:expr) => {
        $cx.listener(move |$e, _: &ClickEvent, _, cx| {
            $body;
            cx.notify();
        })
    };
    ($cx:expr, move |$e:ident| $body:expr) => {
        $cx.listener(move |$e, _: &ClickEvent, _, cx| {
            $body;
            cx.notify();
        })
    };
    // Two-parameter form: binds the listener's `&mut Context` to the
    // caller-supplied name, so the body can forward it to methods that
    // need mutable access to the view's context.
    ($cx:expr, |$e:ident, $c:ident| $body:expr) => {
        $cx.listener(move |$e, _: &ClickEvent, _, $c| {
            $body;
            $c.notify();
        })
    };
    ($cx:expr, move |$e:ident, $c:ident| $body:expr) => {
        $cx.listener(move |$e, _: &ClickEvent, _, $c| {
            $body;
            $c.notify();
        })
    };
}

// ---------------------------------------------------------------- palette --

const INK: u32 = 0x2b1d3f;
const MUTED: u32 = 0x817791;
const BG: u32 = 0xece9f1;
const STAGE: u32 = 0xe2dee9;
const TEAL: u32 = 0x2ec2bd;
const TEAL_DARK: u32 = 0x149b98;
const TEAL_SOFT: u32 = 0xd8f4f2;
const CANVAS_BLUE: u32 = 0x2563eb;
const GOLD: u32 = 0xffc638;
const WHITE: u32 = 0xffffff;
const CHIP: u32 = 0xf4f1f8;
const GUIDE: u32 = 0xff4fa3;

/// Legacy palette grid — the inspector now uses the full ColorPicker.
#[allow(dead_code)]
const SWATCHES: [u32; 16] = [
    0x2b1d3f, 0xffffff, 0x817791, 0xe5484d, 0xff8a3d, 0xffc638, 0x8bd650, 0x2ec2bd, 0x3b82f6,
    0x6366f1, 0xa855f7, 0xec4899, 0xf7c6d9, 0xbfe3f5, 0xd9d2e8, 0x34495e,
];

const PAGE_SIZES: [(&str, f32, f32); 5] = [
    ("Square post", 1080., 1080.),
    ("Story", 1080., 1920.),
    ("Slide", 1920., 1080.),
    ("A4 page", 794., 1123.),
    ("Banner", 1500., 500.),
];

type P = (f32, f32);

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn with_tooltip(element: Stateful<Div>, text: impl Into<String>) -> Stateful<Div> {
    let text = text.into();
    element.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
}

// ------------------------------------------------------------------ model --

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Rect,
    Ellipse,
    Triangle,
    Diamond,
    Star,
    Hexagon,
    Heart,
    Arrow,
    Cross,
    Cloud,
    Parallelogram,
    Trapezoid,
    Pentagon,
    Octagon,
    Speech,
    /// A smooth sinusoidal band (two periods across the width) used for
    /// wave dividers, poster borders and organic layout shapes.
    Wave,
    /// A half-disc with a flat bottom edge.
    Semicircle,
    /// An organic blob built from two overlapping sine harmonics — the
    /// "sticker / decorative shape" look.
    Blob,
    Line,
    Draw,
    Text,
    /// A bitmap image placed on the canvas. The decoded pixels live in
    /// `Editor::image_assets`; the item stores geometry, crop and a
    /// reference to the asset.
    Image,
    /// A container node in the scene tree (Godot-style). Groups have
    /// no visual representation on the canvas; they exist only to
    /// organise other items hierarchically.
    Group,
}

/// The style of an item's fill gradient.
#[derive(Clone, Copy, PartialEq)]
enum GradKind {
    Linear,
    Radial,
}

impl GradKind {
    fn label(self) -> &'static str {
        match self {
            GradKind::Linear => "Linear",
            GradKind::Radial => "Radial",
        }
    }

    fn name(self) -> &'static str {
        self.label()
    }

    fn from_name(s: &str) -> GradKind {
        match s {
            "Radial" => GradKind::Radial,
            _ => GradKind::Linear,
        }
    }
}

/// Horizontal text alignment, matching Canva/Figma's three-way control.
#[derive(Clone, Copy, PartialEq)]
enum TextAlign {
    Left,
    Center,
    Right,
}

#[allow(dead_code)]
impl TextAlign {
    const ALL: [TextAlign; 3] = [TextAlign::Left, TextAlign::Center, TextAlign::Right];

    fn label(self) -> &'static str {
        match self {
            TextAlign::Left => "Left",
            TextAlign::Center => "Center",
            TextAlign::Right => "Right",
        }
    }
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Rect => "Rectangle",
            Kind::Ellipse => "Ellipse",
            Kind::Triangle => "Triangle",
            Kind::Diamond => "Diamond",
            Kind::Star => "Star",
            Kind::Hexagon => "Hexagon",
            Kind::Heart => "Heart",
            Kind::Arrow => "Arrow",
            Kind::Cross => "Cross",
            Kind::Cloud => "Cloud",
            Kind::Parallelogram => "Parallelogram",
            Kind::Trapezoid => "Trapezoid",
            Kind::Pentagon => "Pentagon",
            Kind::Octagon => "Octagon",
            Kind::Speech => "Speech bubble",
            Kind::Wave => "Wave",
            Kind::Semicircle => "Semicircle",
            Kind::Blob => "Blob",
            Kind::Line => "Line",
            Kind::Draw => "Drawing",
            Kind::Text => "Text",
            Kind::Image => "Image",
            Kind::Group => "Group",
        }
    }

    /// Lines and drawings are open paths with no fill.
    fn is_open(self) -> bool {
        matches!(self, Kind::Line | Kind::Draw)
    }

    /// Groups and text have no polygon outline on the canvas.
    #[allow(dead_code)]
    fn is_shape(self) -> bool {
        !matches!(
            self,
            Kind::Line | Kind::Draw | Kind::Text | Kind::Image | Kind::Group
        )
    }
}

/// (shape, corner radius %) shown in the shapes gallery.
const SHAPES: [(Kind, i32); 20] = [
    (Kind::Rect, 0),
    (Kind::Rect, 35),
    (Kind::Ellipse, 0),
    (Kind::Triangle, 0),
    (Kind::Diamond, 0),
    (Kind::Star, 0),
    (Kind::Hexagon, 0),
    (Kind::Heart, 0),
    (Kind::Arrow, 0),
    (Kind::Cross, 0),
    (Kind::Cloud, 0),
    (Kind::Blob, 0),
    (Kind::Wave, 0),
    (Kind::Semicircle, 0),
    (Kind::Parallelogram, 0),
    (Kind::Trapezoid, 0),
    (Kind::Pentagon, 0),
    (Kind::Octagon, 0),
    (Kind::Speech, 18),
    (Kind::Line, 0),
];

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Original,
    Vivid,
    Soft,
    Mono,
    Warm,
}

impl Look {
    const ALL: [Look; 5] = [
        Look::Original,
        Look::Vivid,
        Look::Soft,
        Look::Mono,
        Look::Warm,
    ];

    fn label(self) -> &'static str {
        match self {
            Look::Original => "Original",
            Look::Vivid => "Vivid",
            Look::Soft => "Soft",
            Look::Mono => "Mono",
            Look::Warm => "Warm",
        }
    }

    fn swatch(self) -> (u32, u32) {
        match self {
            Look::Original => (0x8fa9d9, 0xe8c9a8),
            Look::Vivid => (0x5b7fe0, 0xf08a63),
            Look::Soft => (0xc9cbe6, 0xeed3d3),
            Look::Mono => (0x8c8c8c, 0x555555),
            Look::Warm => (0xe9a66a, 0xb9783f),
        }
    }
}

/// Per-element colour adjustments from the Tune panel.
#[derive(Clone, Copy, PartialEq)]
struct Tune {
    b: i32,
    h: i32,
    s: i32,
    look: Look,
}

impl Tune {
    const NEUTRAL: Tune = Tune {
        b: 0,
        h: 0,
        s: 0,
        look: Look::Original,
    };
}

/// A rich-text style override for a byte range inside an Item's text.
#[derive(Clone, PartialEq, Debug)]
struct TextSpan {
    start: usize,
    end: usize,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    color: Option<u32>,
}

#[derive(Clone, PartialEq)]
struct Item {
    id: u32,
    kind: Kind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rot: f32,
    fill: u32,
    /// End colour used when `gradient` is enabled.
    gradient_to: u32,
    gradient: bool,
    outline: u32,
    line_w: i32,
    opacity: i32,
    radius: i32,
    text: String,
    /// Native OS font family used by this text element.
    font_family: String,
    font: i32,
    bold: bool,
    /// Rich-text formatting flags applied to the whole text element.
    italic: bool,
    underline: bool,
    align: TextAlign,
    /// Multiplier on the default 1.3 line height.
    line_height: f32,
    /// Letter-spacing in font-size units (0 = default).
    letter_spacing: f32,
    /// Normalised (0..1 of the box) points for lines and drawings.
    pts: Vec<P>,
    /// Whether a pen drawing is a closed, filled path.
    closed: bool,
    tune: Tune,
    locked: bool,
    /// When true the element is invisible on the canvas (Godot-style
    /// "hidden in scene tree" toggle) and excluded from SVG export.
    hidden: bool,
    /// Optional custom name shown in the object tree. Falls back to the
    /// kind label or the first words of `text`.
    name: Option<String>,
    /// Strikethrough flag for text elements (item-level base; per-range
    /// overrides live in `text_spans`).
    strikethrough: bool,
    /// Byte-range rich-text overrides inside `text`.
    text_spans: Vec<TextSpan>,
    /// Referenced image asset (Kind::Image only).
    image_id: Option<u32>,
    /// Non-destructive crop: fractions of the image hidden on the
    /// (left, top, right, bottom) edges. All zero = show everything.
    image_crop: (f32, f32, f32, f32),
    /// Parent group id. `None` means the item is a root-level node in
    /// the scene tree.
    parent: Option<u32>,
    /// Gradient style: linear at `gradient_angle`, or radial.
    gradient_kind: GradKind,
    /// Linear gradient direction in degrees (0 = left→right, 90 = top→bottom).
    gradient_angle: i32,
    /// When true the gradient's end colour fades to transparent — the
    /// aurora / glass-glow look.
    gradient_fade: bool,
    /// Soft drop shadow enabled (shapes and images; text is excluded).
    shadow: bool,
    /// Shadow tint.
    shadow_color: u32,
    /// Shadow blur radius in page pixels.
    shadow_blur: i32,
    /// Shadow offset in page pixels.
    shadow_dx: i32,
    shadow_dy: i32,
}

impl Item {
    fn new(kind: Kind, x: f32, y: f32, w: f32, h: f32, fill: u32) -> Self {
        Self {
            id: 0,
            kind,
            x,
            y,
            w,
            h,
            rot: 0.,
            fill,
            gradient_to: WHITE,
            gradient: false,
            outline: INK,
            line_w: 0,
            opacity: 100,
            radius: 0,
            text: String::new(),
            font_family: ".SystemUIFont".to_string(),
            font: 48,
            bold: false,
            italic: false,
            underline: false,
            align: TextAlign::Left,
            line_height: 1.3,
            letter_spacing: 0.,
            strikethrough: false,
            text_spans: Vec::new(),
            image_id: None,
            image_crop: (0., 0., 0., 0.),
            pts: Vec::new(),
            closed: false,
            tune: Tune::NEUTRAL,
            locked: false,
            hidden: false,
            name: None,
            parent: None,
            gradient_kind: GradKind::Linear,
            gradient_angle: 135,
            gradient_fade: false,
            shadow: false,
            shadow_color: 0x2b1d3f,
            shadow_blur: 16,
            shadow_dx: 0,
            shadow_dy: 10,
        }
    }

    fn center(&self) -> P {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }

    /// The label shown for this element in the object tree and the
    /// context menu. Prefers a user-set name, then the text content,
    /// then the kind label.
    fn display_name(&self) -> String {
        if let Some(n) = &self.name {
            if !n.trim().is_empty() {
                return n.clone();
            }
        }
        if self.kind == Kind::Text && !self.text.trim().is_empty() {
            let first = self.text.split('\n').next().unwrap_or("");
            let t = first.trim();
            if t.chars().count() > 22 {
                let mut out: String = t.chars().take(22).collect();
                out.push('…');
                return out;
            }
            return t.to_string();
        }
        self.kind.label().to_string()
    }
}

#[derive(Clone, PartialEq)]
struct Doc {
    items: Vec<Item>,
    page_w: f32,
    page_h: f32,
    bg: u32,
}

#[derive(Clone)]
struct Step {
    #[allow(dead_code)]
    label: String,
    doc: Doc,
}

#[derive(Clone)]
struct StudioTab {
    path: Option<PathBuf>,
    project_name: String,
    doc: Doc,
    steps: Vec<Step>,
    cursor: usize,
    image_assets: Vec<ImageAsset>,
    next_id: u32,
    next_image_id: u32,
    zoom: f32,
    fit: bool,
    pan: P,
    show_grid: bool,
    tool: Tool,
    expanded: HashSet<u32>,
    selected: Option<u32>,
    selected_set: Vec<u32>,
    auto_canvas: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Select,
    Shapes,
    Text,
    Draw,
    Pen,
    Hand,
    Tune,
    Canvas,
}

#[derive(Clone, Copy, PartialEq)]
enum CanvasDimension {
    Width,
    Height,
}

impl Tool {
    const ALL: [Tool; 8] = [
        Tool::Select,
        Tool::Shapes,
        Tool::Text,
        Tool::Draw,
        Tool::Pen,
        Tool::Hand,
        Tool::Tune,
        Tool::Canvas,
    ];

    fn icon(self) -> &'static str {
        match self {
            Tool::Select => {
                "<path d='M4.037 4.688a.495.495 0 0 1 .651-.651l16 6.5a.5.5 0 0 1-.063.947l-6.124 1.58a2 2 0 0 0-1.438 1.435l-1.579 6.126a.5.5 0 0 1-.947.063z'/>"
            }
            Tool::Shapes => {
                "<path d='M8.3 10a.7.7 0 0 1-.626-1.079L11.4 3a.7.7 0 0 1 1.198-.043L16.3 8.9a.7.7 0 0 1-.572 1.1Z'/><rect x='3' y='14' width='7' height='7' rx='1'/><circle cx='17.5' cy='17.5' r='3.5'/>"
            }
            Tool::Text => "",
            Tool::Draw => {
                "<path d='M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z'/><path d='m15 5 4 4'/>"
            }
            Tool::Pen => {
                "<path d='m12 20 8.5-8.5a2.12 2.12 0 0 0-3-3L9 17v3z'/><path d='m16 6 3 3'/><path d='M4 20h5'/><path d='M5 16 3 14l7-7 2 2'/>"
            }
            Tool::Hand => {
                "<path d='M18 11V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2'/><path d='M14 10V4a2 2 0 0 0-2-2a2 2 0 0 0-2 2v2'/><path d='M10 10.5V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2v8'/><path d='M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15'/>"
            }
            Tool::Tune => {
                "<line x1='21' x2='14' y1='4' y2='4'/><line x1='10' x2='3' y1='4' y2='4'/><line x1='21' x2='12' y1='12' y2='12'/><line x1='8' x2='3' y1='12' y2='12'/><line x1='21' x2='16' y1='20' y2='20'/><line x1='12' x2='3' y1='20' y2='20'/><line x1='14' x2='14' y1='2' y2='6'/><line x1='8' x2='8' y1='10' y2='14'/><line x1='16' x2='16' y1='18' y2='22'/>"
            }
            Tool::Canvas => {
                "<rect x='4' y='4' width='16' height='16' rx='1'/><path d='M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5'/><path d='M4 12h4M16 12h4M12 4v4M12 16v4'/>"
            }
        }
    }
}

fn perf_tool(tool: Tool) -> perf_kit::Tool {
    match tool {
        Tool::Select => perf_kit::Tool::Select,
        Tool::Shapes => perf_kit::Tool::Shapes,
        Tool::Text => perf_kit::Tool::Text,
        Tool::Draw => perf_kit::Tool::Draw,
        Tool::Pen => perf_kit::Tool::Pen,
        Tool::Hand => perf_kit::Tool::Hand,
        Tool::Tune => perf_kit::Tool::Tune,
        // The performance runtime has no page-resize tool; it does not
        // participate in item hit-testing, so Select is the correct runtime
        // mode while the editor owns the canvas resize interaction.
        Tool::Canvas => perf_kit::Tool::Select,
    }
}

const ICON_UNDO: &str =
    "<path d='M9 14 4 9l5-5'/><path d='M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11'/>";
const ICON_REDO: &str =
    "<path d='m15 14 5-5-5-5'/><path d='M20 9H9.5A5.5 5.5 0 0 0 4 14.5A5.5 5.5 0 0 0 9.5 20H13'/>";

// ----- alignment icons (Canva-style horizontal & vertical) -----

const ICON_ALIGN_LEFT: &str = "<line x1='3' y1='4' x2='21' y2='4'/><line x1='3' y1='9' x2='13' y2='9'/>\
     <line x1='3' y1='14' x2='16' y2='14'/><line x1='3' y1='19' x2='11' y2='19'/>";
const ICON_ALIGN_CENTER: &str = "<line x1='3' y1='4' x2='21' y2='4'/><line x1='6' y1='9' x2='18' y2='9'/>\
     <line x1='4' y1='14' x2='20' y2='14'/><line x1='7' y1='19' x2='17' y2='19'/>";
const ICON_ALIGN_RIGHT: &str = "<line x1='3' y1='4' x2='21' y2='4'/><line x1='11' y1='9' x2='21' y2='9'/>\
     <line x1='8' y1='14' x2='21' y2='14'/><line x1='13' y1='19' x2='21' y2='19'/>";
const ICON_ALIGN_TOP: &str = "<line x1='4' y1='3' x2='4' y2='21'/><line x1='9' y1='3' x2='9' y2='13'/>\
     <line x1='14' y1='3' x2='14' y2='16'/><line x1='19' y1='3' x2='19' y2='11'/>";
const ICON_ALIGN_MIDDLE: &str = "<line x1='4' y1='3' x2='4' y2='21'/><line x1='9' y1='6' x2='9' y2='18'/>\
     <line x1='14' y1='4' x2='14' y2='20'/><line x1='19' y1='7' x2='19' y2='17'/>";
const ICON_ALIGN_BOTTOM: &str = "<line x1='4' y1='3' x2='4' y2='21'/><line x1='9' y1='11' x2='9' y2='21'/>\
     <line x1='14' y1='8' x2='14' y2='21'/><line x1='19' y1='13' x2='19' y2='21'/>";

// ----- text formatting icon -----

const ICON_BOLD: &str = "<path d='M6 4h8a4 4 0 0 1 0 8H6z'/><path d='M6 12h9a4 4 0 0 1 0 8H6z'/>";

// ----- arrange (z-order) icons -----

const ICON_FORWARD: &str = "<path d='m18 15-6-6-6 6'/>";
const ICON_BACKWARD: &str = "<path d='m6 9 6 6 6-6'/>";
const ICON_TO_FRONT: &str = "<path d='m18 11-6-6-6 6'/><path d='m18 17-6-6-6 6'/>";
const ICON_TO_BACK: &str = "<path d='m6 7 6 6 6-6'/><path d='m6 13 6 6 6-6'/>";

// ----- action icons -----

const ICON_DUPLICATE: &str = "<rect width='14' height='14' x='8' y='8' rx='2' ry='2'/>\
     <path d='M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2'/>";
const ICON_LOCK: &str = "<rect width='18' height='11' x='3' y='11' rx='2' ry='2'/>\
     <path d='M7 11V7a5 5 0 0 1 10 0v4'/>";
const ICON_UNLOCK: &str = "<rect width='18' height='11' x='3' y='11' rx='2' ry='2'/>\
     <path d='M7 11V7a5 5 0 0 1 9.9-1'/>";
const ICON_DELETE: &str = "<path d='M3 6h18'/><path d='M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6'/>\
     <path d='M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2'/>";
const ICON_COPY: &str = "<rect width='14' height='14' x='8' y='8' rx='2' ry='2'/>\
     <path d='M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2'/>";
const ICON_PASTE: &str = "<path d='M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2'/>\
     <rect width='8' height='4' x='8' y='2' rx='1' ry='1'/>";

// ----- object tree icons (Godot-style scene tree) -----

const ICON_SCENE_TREE: &str = "<path d='M12 2 2 7l10 5 10-5-10-5z'/><path d='M2 12l10 5 10-5'/>\
     <path d='M2 17l10 5 10-5'/>";
const ICON_EYE: &str =
    "<path d='M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z'/><circle cx='12' cy='12' r='3'/>";
const ICON_EYE_OFF: &str = "<path d='M9.88 9.88a3 3 0 1 0 4.24 4.24'/>\
     <path d='M10.73 5.08A10.43 10.43 0 0 1 12 5c7 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68'/>\
     <path d='M6.61 6.61A13.526 13.526 0 0 0 2 12s3 7 10 7a9.74 9.74 0 0 0 5.39-1.61'/>\
     <line x1='2' x2='22' y1='2' y2='22'/>";
const ICON_SEARCH: &str = "<circle cx='11' cy='11' r='8'/><path d='m21 21-4.3-4.3'/>";
const ICON_MORE: &str =
    "<circle cx='12' cy='5' r='1'/><circle cx='12' cy='12' r='1'/><circle cx='12' cy='19' r='1'/>";

// ----- tree / hierarchy icons (Godot scene-tree style) -----

/// Right-pointing triangle for a collapsed node.
const ICON_TREE_COLLAPSED: &str = "<path d='M9 6l6 6-6 6V6z'/>";
/// Down-pointing triangle for an expanded node.
const ICON_TREE_EXPANDED: &str = "<path d='M6 9h12l-6 6-6-6z'/>";
/// Group/folder icon.
const ICON_GROUP: &str =
    "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>";
/// "Ungroup" — folder with a minus.
const ICON_UNGROUP: &str = "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>\
     <line x1='9' y1='13' x2='15' y2='13'/>";

// ----- rich-text formatting icons -----

const ICON_ITALIC: &str = "<line x1='19' y1='4' x2='10' y2='4'/><line x1='14' y1='20' x2='5' y2='20'/>\
     <line x1='15' y1='4' x2='9' y2='20'/>";
const ICON_UNDERLINE: &str =
    "<path d='M6 4v6a6 6 0 0 0 12 0V4'/><line x1='4' y1='20' x2='20' y2='20'/>";
const ICON_STRIKETHROUGH: &str = "<path d='M16 4H9a3 3 0 0 0-2.83 4M14 12a4 4 0 0 1 0 8H6'/><line x1='4' y1='12' x2='20' y2='12'/>";
const ICON_CLEAR_FORMAT: &str = "<path d='M4 7V4h16v3'/><path d='M5 20h6'/><path d='M13 4 8 20'/><line x1='3' y1='10' x2='21' y2='22'/>";

// ----- image / project icons -----

const ICON_IMAGE: &str = "<rect width='18' height='18' x='3' y='3' rx='2' ry='2'/><circle cx='9' cy='9' r='2'/><path d='m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21'/>";
const ICON_UPLOAD: &str = "<path d='M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4'/><polyline points='17 8 12 3 7 8'/><line x1='12' y1='3' x2='12' y2='15'/>";
const ICON_SAVE: &str = "<path d='M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z'/><path d='M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7'/><path d='M7 3v4a1 1 0 0 0 1 1h7'/>";
const ICON_OPEN: &str = "<path d='m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.93 1.5H4a2 2 0 0 1-2-2V5c0-1.1.9-2 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2'/>";
const ICON_DOWNLOAD: &str = "<path d='M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4'/><polyline points='7 10 12 15 17 10'/><line x1='12' y1='15' x2='12' y2='3'/>";
const ICON_CHEVRON: &str = "<path d='m6 9 6 6 6-6'/>";
const ICON_ROTATE_CW: &str =
    "<path d='M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8'/><path d='M21 3v5h-5'/>";
const ICON_ROTATE_CCW: &str =
    "<path d='M3 12a9 9 0 1 0 9-9c-2.52 0-4.93 1-6.74 2.74L3 8'/><path d='M3 3v5h5'/>";
const ICON_FLIP_H: &str = "<path d='M8 3H5a2 2 0 0 0-2 2v14c0 1.1.9 2 2 2h3'/><path d='M16 3h3a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-3'/><line x1='12' y1='2' x2='12' y2='22'/>";
const ICON_FLIP_V: &str = "<path d='M3 8V5a2 2 0 0 1 2-2h14c1.1 0 2 .9 2 2v3'/><path d='M3 16v3a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-3'/><line x1='2' y1='12' x2='22' y2='12'/>";
const ICON_SUN: &str = "<circle cx='12' cy='12' r='4'/><path d='M12 2v2'/><path d='M12 20v2'/><path d='m4.93 4.93 1.41 1.41'/><path d='m17.66 17.66 1.41 1.41'/><path d='M2 12h2'/><path d='M20 12h2'/><path d='m6.34 17.66-1.41 1.41'/><path d='m19.07 4.93-1.41 1.41'/>";
const ICON_MOON: &str = "<path d='M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z'/>";
const ICON_PLUS_CIRCLE: &str = "<circle cx='12' cy='12' r='10'/><line x1='12' y1='8' x2='12' y2='16'/><line x1='8' y1='12' x2='16' y2='12'/>";
const ICON_MINUS_CIRCLE: &str =
    "<circle cx='12' cy='12' r='10'/><line x1='8' y1='12' x2='16' y2='12'/>";
const ICON_PALETTE: &str = "<circle cx='13.5' cy='6.5' r='.5'/><circle cx='17.5' cy='10.5' r='.5'/><circle cx='8.5' cy='7.5' r='.5'/><circle cx='6.5' cy='12.5' r='.5'/><path d='M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z'/>";
const ICON_HISTORY: &str = "<path d='M3 12a9 9 0 1 0 9-9c-2.52 0-4.93 1-6.74 2.74L3 8'/><path d='M3 3v5h5'/><path d='M12 7v5l4 2'/>";
const ICON_CONTRAST: &str = "<circle cx='12' cy='12' r='10'/><path d='M12 18a6 6 0 0 0 0-12v12z'/>";
const ICON_INVERT: &str = "<circle cx='12' cy='12' r='10'/><path d='M12 18a6 6 0 0 1 0-12v12z'/>";
const ICON_DROPLET: &str = "<path d='M12 22a7 7 0 0 0 7-7c0-2-1-3.9-3-5.5s-3.5-4-4-6.5c-.5 2.5-2 4.9-4 6.5C6 11.1 5 13 5 15a7 7 0 0 0 7 7z'/>";
const ICON_CROP: &str = "<path d='M6 2v14a2 2 0 0 0 2 2h14'/><path d='M18 22V8a2 2 0 0 0-2-2H2'/>";
const ICON_DUOTONE: &str = "<circle cx='12' cy='12' r='9'/><path d='M12 3a9 9 0 0 1 0 18z'/><circle cx='12' cy='12' r='1.5'/>";
const ICON_GRAIN: &str = "<circle cx='7' cy='7' r='1'/><circle cx='12' cy='5' r='1'/><circle cx='17' cy='9' r='1'/><circle cx='8' cy='13' r='1'/><circle cx='14' cy='15' r='1'/><circle cx='6' cy='18' r='1'/><circle cx='18' cy='18' r='1'/><circle cx='11' cy='19' r='1'/>";

/// Returns the small inline SVG body that represents a `Kind` in the object tree
/// and the context menu, so each row gets a recognisable glyph.
fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Rect => "<rect x='3' y='4' width='18' height='16' rx='2'/>",
        Kind::Ellipse => "<circle cx='12' cy='12' r='9'/>",
        Kind::Triangle => "<path d='M12 3 22 21 2 21Z'/>",
        Kind::Diamond => "<path d='M12 2 22 12 12 22 2 12Z'/>",
        Kind::Star => "<path d='M12 2l3 7h7l-5.5 4.5L18 21l-6-4-6 4 1.5-7.5L2 9h7z'/>",
        Kind::Hexagon => "<path d='M7 3h10l4 7-4 7H7l-4-7z'/>",
        Kind::Heart => "<path d='M12 21s-7-5-9-10a5 5 0 0 1 9-3 5 5 0 0 1 9 3c-2 5-9 10-9 10z'/>",
        Kind::Arrow => "<path d='M3 10h11l-3-3 4 5-4 5 3-3H3z'/>",
        Kind::Cross => "<path d='M9 3h6v6h6v6h-6v6H9v-6H3V9h6z'/>",
        Kind::Cloud => "<path d='M6 18a4 4 0 0 1 0-8 6 6 0 0 1 11-2 4 4 0 1 1 1 10z'/>",
        Kind::Parallelogram => "<path d='m6 4h15l-6 16H0z'/>",
        Kind::Trapezoid => "<path d='m6 4h12l4 16H2z'/>",
        Kind::Pentagon => "<path d='m12 3 9 7-3 11H6L3 10z'/>",
        Kind::Octagon => "<path d='m7 3h10l4 4v10l-4 4H7l-4-4V7z'/>",
        Kind::Speech => "<path d='M4 4h16v12H12l-5 5v-5H4z'/>",
        Kind::Wave => "<path d='M2 9c3-5 6 5 9 0s6 5 11 0'/><path d='M2 15c3-5 6 5 9 0s6 5 11 0'/>",
        Kind::Semicircle => "<path d='M3 17a9 9 0 0 1 18 0z'/>",
        Kind::Blob => "<path d='M12 3c4 0 9 3 9 8s-1 10-8 10-10-3-10-9 5-9 9-9z'/>",
        Kind::Line => "<line x1='4' y1='20' x2='20' y2='4'/>",
        Kind::Draw => "<path d='M3 18c4-1 9-9 13-9 3 0 5 2 5 5'/>",
        Kind::Image => {
            "<rect width='18' height='18' x='3' y='3' rx='2' ry='2'/><circle cx='9' cy='9' r='2'/><path d='m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21'/>"
        }
        Kind::Text => "<path d='M4 6h16M4 6v0M12 6v14M9 20h6'/>",
        Kind::Group => {
            "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>"
        }
    }
}

/// A slider in the side panel.
#[derive(Clone, Copy, PartialEq)]
enum Param {
    Brightness,
    Hue,
    Saturation,
    Opacity,
    Radius,
    FontSize,
    Width,
    /// Line-height multiplier × 100 (so 130 = 1.3). Text inspector only.
    LineHeight,
    /// Letter spacing in 1/100 em (so 0 = 0.0em, 50 = 0.5em). Text only.
    LetterSpacing,
    /// Image crop, left/top/right/bottom, in % of the natural image.
    ImageCropL,
    ImageCropT,
    ImageCropR,
    ImageCropB,
    /// Export region rectangle in page pixels.
    RegionX,
    RegionY,
    RegionW,
    RegionH,
    /// Linear gradient angle in degrees (0 = left→right, 90 = top→bottom).
    GradientAngle,
    /// Drop-shadow blur radius in page pixels.
    ShadowBlur,
    /// Drop-shadow horizontal offset in page pixels.
    ShadowOffX,
    /// Drop-shadow vertical offset in page pixels.
    ShadowOffY,
}

impl Param {
    const COUNT: usize = 21;

    fn index(self) -> usize {
        match self {
            Param::Brightness => 0,
            Param::Hue => 1,
            Param::Saturation => 2,
            Param::Opacity => 3,
            Param::Radius => 4,
            Param::FontSize => 5,
            Param::Width => 6,
            Param::LineHeight => 7,
            Param::LetterSpacing => 8,
            Param::ImageCropL => 9,
            Param::ImageCropT => 10,
            Param::ImageCropR => 11,
            Param::ImageCropB => 12,
            Param::RegionX => 13,
            Param::RegionY => 14,
            Param::RegionW => 15,
            Param::RegionH => 16,
            Param::GradientAngle => 17,
            Param::ShadowBlur => 18,
            Param::ShadowOffX => 19,
            Param::ShadowOffY => 20,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Param::Brightness => "Brightness",
            Param::Hue => "Hue",
            Param::Saturation => "Saturation",
            Param::Opacity => "Opacity",
            Param::Radius => "Corner radius",
            Param::FontSize => "Font size",
            Param::Width => "Line width",
            Param::LineHeight => "Line height",
            Param::LetterSpacing => "Letter spacing",
            Param::ImageCropL => "Crop left",
            Param::ImageCropT => "Crop top",
            Param::ImageCropR => "Crop right",
            Param::ImageCropB => "Crop bottom",
            Param::RegionX => "Region X",
            Param::RegionY => "Region Y",
            Param::RegionW => "Region width",
            Param::RegionH => "Region height",
            Param::GradientAngle => "Angle",
            Param::ShadowBlur => "Blur",
            Param::ShadowOffX => "Offset X",
            Param::ShadowOffY => "Offset Y",
        }
    }

    fn range(self) -> (i32, i32) {
        match self {
            Param::Hue => (-180, 180),
            Param::Brightness | Param::Saturation => (-100, 100),
            Param::Opacity | Param::Radius => (0, 100),
            Param::FontSize => (8, 240),
            Param::Width => (0, 40),
            Param::LineHeight => (80, 250),
            Param::LetterSpacing => (-50, 200),
            Param::ImageCropL | Param::ImageCropT | Param::ImageCropR | Param::ImageCropB => {
                (0, 50)
            }
            Param::RegionX | Param::RegionY | Param::RegionW | Param::RegionH => (0, 4096),
            Param::GradientAngle => (0, 360),
            Param::ShadowBlur => (0, 80),
            Param::ShadowOffX | Param::ShadowOffY => (-40, 40),
        }
    }

    /// Step used by the inspector's −/+ steppers.
    fn step(self) -> i32 {
        match self {
            Param::Hue => 15,
            Param::Brightness | Param::Saturation => 5,
            Param::Opacity | Param::Radius => 5,
            Param::FontSize => 4,
            Param::Width => 2,
            Param::LineHeight => 5,
            Param::LetterSpacing => 5,
            Param::ImageCropL | Param::ImageCropT | Param::ImageCropR | Param::ImageCropB => 5,
            Param::RegionX | Param::RegionY | Param::RegionW | Param::RegionH => 10,
            Param::GradientAngle => 15,
            Param::ShadowBlur => 4,
            Param::ShadowOffX | Param::ShadowOffY => 2,
        }
    }

    fn format(self, v: i32) -> String {
        match self {
            Param::Hue => format!("{v}°"),
            Param::Brightness | Param::Saturation => {
                if v == 0 {
                    "0".to_string()
                } else {
                    format!("{v:+}")
                }
            }
            Param::Opacity | Param::Radius => format!("{v}%"),
            Param::FontSize | Param::Width => format!("{v}"),
            Param::LineHeight => format!("{:.2}", v as f32 / 100.),
            Param::LetterSpacing => format!("{:.2}em", v as f32 / 100.),
            Param::ImageCropL | Param::ImageCropT | Param::ImageCropR | Param::ImageCropB => {
                format!("{v}%")
            }
            Param::RegionX | Param::RegionY | Param::RegionW | Param::RegionH => {
                format!("{v}px")
            }
            Param::GradientAngle => format!("{v}°"),
            Param::ShadowBlur | Param::ShadowOffX | Param::ShadowOffY => format!("{v}px"),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Swatch {
    Fill,
    Outline,
    Background,
    /// Drop-shadow colour (Effects section).
    Shadow,
}

#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Size(i8, i8),
    Rotate,
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
    Right,
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy)]
enum PenHandle {
    In,
    Out,
}

#[derive(Clone)]
enum Drag {
    None,
    Move {
        id: u32,
        last: P,
        raw: P,
    },
    Resize {
        id: u32,
        handle: (i8, i8),
        start: Item,
    },
    Rotate {
        id: u32,
    },
    Create {
        id: u32,
        start: P,
    },
    Draw,
    Pen {
        index: usize,
        handle: Option<PenHandle>,
    },
    Pan {
        last: Point<Pixels>,
    },
    Param(Param),
    /// Marquee (rubber-band) selection: the user dragged on an empty area
    /// of the canvas with the Select tool. The two points are in page
    /// coordinates; on release every item whose bounds intersect the
    /// rectangle gets added to `selected_set`.
    Marquee {
        start: P,
        current: P,
    },
    /// Dragging a panel splitter: resizes the scene-tree panel (left) or
    /// the inspector panel (right), Illustrator-style.
    PanelResize {
        side: PanelSide,
        start_x: Pixels,
        start_w: f32,
    },
    /// Resizes the page from its right edge, bottom edge, or bottom-right
    /// corner. The page's top-left corner remains anchored while dragging.
    CanvasResize {
        handle: (i8, i8),
        start: Point<Pixels>,
        start_w: f32,
        start_h: f32,
        start_pan: P,
    },
}

/// Which docked panel a splitter resizes.
#[derive(Clone, Copy, PartialEq)]
enum PanelSide {
    Left,
    Right,
}

/// Right-click context menu, modelled after Godot's node context menu.
struct ContextMenu {
    /// Where the menu should appear, in window pixels.
    pos: Point<Pixels>,
    /// The element the menu was opened on. `None` means it was opened on
    /// the empty canvas (a slim "Paste / New here" variant).
    target: Option<u32>,
}

/// In-progress rename in the object tree.
struct Rename {
    id: u32,
    buf: String,
}

struct Guide {
    vertical: bool,
    pos: f32,
}

#[derive(Clone, Copy)]
struct PenPoint {
    point: P,
    in_handle: P,
    out_handle: P,
}

// --------------------------------------------------------------- geometry --

fn rotate(p: P, c: P, deg: f32) -> P {
    let (s, co) = deg.to_radians().sin_cos();
    let (dx, dy) = (p.0 - c.0, p.1 - c.1);
    (c.0 + dx * co - dy * s, c.1 + dx * s + dy * co)
}

/// Builds a perfectly rounded rectangle. The corner radius is clamped so it
/// never exceeds half the shorter side, and each corner is sampled with enough
/// sub-steps (16) to look smooth at any zoom level.
fn rounded_rect(w: f32, h: f32, pct: i32) -> Vec<P> {
    // Clamp the radius to half the shorter side so the corners never overlap
    // and the shape stays perfectly convex even at 100%.
    let max_r = (w.min(h) / 2.).max(0.);
    let r = (max_r * (pct as f32 / 100.).clamp(0., 1.)).max(0.);
    if r < 0.5 {
        return vec![(0., 0.), (w, 0.), (w, h), (0., h)];
    }
    // 16 sub-steps per corner -> 64 points total, smooth at any zoom.
    const STEPS: usize = 16;
    let corners = [
        (r, r, 180.),
        (w - r, r, 270.),
        (w - r, h - r, 0.),
        (r, h - r, 90.),
    ];
    let mut out = Vec::with_capacity(4 * (STEPS + 1));
    for (cx, cy, start) in corners {
        for i in 0..=STEPS {
            let a = (start + 90. * i as f32 / STEPS as f32).to_radians();
            out.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    out
}

/// Closed outline of a shape in its own box (0..w, 0..h).
fn local_outline(kind: Kind, w: f32, h: f32, radius: i32) -> Vec<P> {
    match kind {
        Kind::Rect => rounded_rect(w, h, radius),
        Kind::Ellipse => (0..72)
            .map(|i| {
                let a = TAU * i as f32 / 72.;
                (w / 2. + w / 2. * a.cos(), h / 2. + h / 2. * a.sin())
            })
            .collect(),
        Kind::Triangle => vec![(w / 2., 0.), (w, h), (0., h)],
        Kind::Diamond => vec![(w / 2., 0.), (w, h / 2.), (w / 2., h), (0., h / 2.)],
        Kind::Image => rounded_rect(w, h, 0),
        Kind::Hexagon => vec![
            (0.25 * w, 0.),
            (0.75 * w, 0.),
            (w, h / 2.),
            (0.75 * w, h),
            (0.25 * w, h),
            (0., h / 2.),
        ],
        Kind::Star => (0..10)
            .map(|i| {
                let a = -PI / 2. + PI * i as f32 / 5.;
                let r = if i % 2 == 0 { 1. } else { 0.42 };
                (w / 2. + w / 2. * r * a.cos(), h / 2. + h / 2. * r * a.sin())
            })
            .collect(),
        Kind::Heart => {
            let raw: Vec<P> = (0..64)
                .map(|i| {
                    let t = TAU * i as f32 / 64.;
                    (
                        16. * t.sin().powi(3),
                        -(13. * t.cos()
                            - 5. * (2. * t).cos()
                            - 2. * (3. * t).cos()
                            - (4. * t).cos()),
                    )
                })
                .collect();
            let min_x = raw.iter().map(|p| p.0).fold(f32::MAX, f32::min);
            let max_x = raw.iter().map(|p| p.0).fold(f32::MIN, f32::max);
            let min_y = raw.iter().map(|p| p.1).fold(f32::MAX, f32::min);
            let max_y = raw.iter().map(|p| p.1).fold(f32::MIN, f32::max);
            raw.into_iter()
                .map(|(x, y)| {
                    (
                        (x - min_x) / (max_x - min_x) * w,
                        (y - min_y) / (max_y - min_y) * h,
                    )
                })
                .collect()
        }
        Kind::Arrow => [
            (0., 0.35),
            (0.6, 0.35),
            (0.6, 0.08),
            (1., 0.5),
            (0.6, 0.92),
            (0.6, 0.65),
            (0., 0.65),
        ]
        .iter()
        .map(|(x, y)| (x * w, y * h))
        .collect(),
        Kind::Cross => vec![
            (w * 0.35, 0.),
            (w * 0.65, 0.),
            (w * 0.65, h * 0.35),
            (w, h * 0.35),
            (w, h * 0.65),
            (w * 0.65, h * 0.65),
            (w * 0.65, h),
            (w * 0.35, h),
            (w * 0.35, h * 0.65),
            (0., h * 0.65),
            (0., h * 0.35),
            (w * 0.35, h * 0.35),
        ],
        Kind::Parallelogram => vec![(w * 0.2, 0.), (w, 0.), (w * 0.8, h), (0., h)],
        Kind::Trapezoid => vec![(w * 0.2, 0.), (w * 0.8, 0.), (w, h), (0., h)],
        Kind::Pentagon => (0..5)
            .map(|i| {
                let a = -PI / 2. + TAU * i as f32 / 5.;
                (w / 2. + w / 2. * a.cos(), h / 2. + h / 2. * a.sin())
            })
            .collect(),
        Kind::Octagon => (0..8)
            .map(|i| {
                let a = PI / 8. + TAU * i as f32 / 8.;
                (w / 2. + w / 2. * a.cos(), h / 2. + h / 2. * a.sin())
            })
            .collect(),
        Kind::Cloud => (0..48)
            .map(|i| {
                let a = TAU * i as f32 / 48.;
                let r = 0.38 + 0.10 * (5. * a).sin().max(0.);
                (w / 2. + w * r * a.cos(), h / 2. + h * r * a.sin())
            })
            .collect(),
        Kind::Speech => vec![
            (w * 0.12, h * 0.12),
            (w * 0.88, h * 0.12),
            (w * 0.88, h * 0.72),
            (w * 0.55, h * 0.72),
            (w * 0.35, h),
            (w * 0.38, h * 0.72),
            (w * 0.12, h * 0.72),
        ],
        // A wavy band: the top and bottom edges trace the same sine curve
        // (two periods), so the thickness stays constant and the shape
        // reads as a ribbon — used for poster borders and wave dividers.
        Kind::Wave => {
            let n = 64;
            let amp = 0.20 * h;
            let mid = 0.5 * h;
            let band = 0.24 * h;
            let wave = |i: usize| mid + amp * (TAU * 2.0 * i as f32 / n as f32).sin();
            let mut pts: Vec<P> = Vec::with_capacity(2 * n + 2);
            for i in 0..=n {
                pts.push((w * i as f32 / n as f32, wave(i) - band));
            }
            for i in (0..=n).rev() {
                pts.push((w * i as f32 / n as f32, wave(i) + band));
            }
            pts
        }
        // Half-disc, flat bottom.
        Kind::Semicircle => (0..=48)
            .map(|i| {
                let a = PI * i as f32 / 48.;
                (w / 2. - w / 2. * a.cos(), h - h * a.sin())
            })
            .collect(),
        // Organic blob: radius modulated by two sine harmonics.
        Kind::Blob => (0..64)
            .map(|i| {
                let a = TAU * i as f32 / 64.;
                let r = 0.60 + 0.14 * (2. * a).sin() + 0.08 * (3. * a).cos();
                (w / 2. + w / 2. * r * a.cos(), h / 2. + h / 2. * r * a.sin())
            })
            .collect(),
        Kind::Line | Kind::Draw | Kind::Text | Kind::Group => Vec::new(),
    }
}

/// The item's outline (or path) in page coordinates, rotation applied.
fn world_points_into(it: &Item, out: &mut Vec<P>) {
    out.clear();
    let c = it.center();
    let local: Vec<P> = match it.kind {
        Kind::Line | Kind::Draw => it.pts.iter().map(|p| (p.0 * it.w, p.1 * it.h)).collect(),
        Kind::Text | Kind::Image | Kind::Group => {
            vec![(0., 0.), (it.w, 0.), (it.w, it.h), (0., it.h)]
        }
        kind => local_outline(kind, it.w, it.h, it.radius),
    };
    out.extend(
        local
            .into_iter()
            .map(|p| rotate((it.x + p.0, it.y + p.1), c, it.rot)),
    );
}

fn world_points(it: &Item) -> Vec<P> {
    let mut out = Vec::new();
    world_points_into(it, &mut out);
    out
}

fn bounds_of(points: &[P]) -> (f32, f32, f32, f32) {
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in points {
        b = (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1));
    }
    b
}

fn pen_curve(points: &[PenPoint]) -> Vec<P> {
    if points.len() < 2 {
        return points.iter().map(|p| p.point).collect();
    }
    let mut out = Vec::with_capacity((points.len() - 1) * 16 + 1);
    for pair in points.windows(2) {
        let a = pair[0];
        let b = pair[1];
        for step in 0..16 {
            let t = step as f32 / 16.0;
            let u = 1.0 - t;
            let x = u * u * u * a.point.0
                + 3.0 * u * u * t * a.out_handle.0
                + 3.0 * u * t * t * b.in_handle.0
                + t * t * t * b.point.0;
            let y = u * u * u * a.point.1
                + 3.0 * u * u * t * a.out_handle.1
                + 3.0 * u * t * t * b.in_handle.1
                + t * t * t * b.point.1;
            out.push((x, y));
        }
    }
    out.push(points.last().unwrap().point);
    out
}

fn in_poly(p: P, poly: &[P]) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn in_poly_arrays(p: P, poly: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[j];
        if (a[1] > p.1) != (b[1] > p.1) && p.0 < (b[0] - a[0]) * (p.1 - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn dist_seg(p: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= 1e-6 {
        0.
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0., 1.)
    };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    ((p.0 - qx).powi(2) + (p.1 - qy).powi(2)).sqrt()
}

fn item_is_open(it: &Item) -> bool {
    it.kind.is_open() && !it.closed
}

fn hit_item_with_points(it: &Item, p: P, tol: f32, pts: &[[f32; 2]]) -> bool {
    if item_is_open(it) {
        let r = (it.line_w as f32 / 2.).max(2.) + tol;
        pts.windows(2)
            .any(|s| dist_seg(p, (s[0][0], s[0][1]), (s[1][0], s[1][1])) <= r)
    } else if pts.len() >= 3 {
        if in_poly_arrays(p, pts) {
            true
        } else {
            pts.iter()
                .zip(pts.iter().cycle().skip(1))
                .any(|(a, b)| dist_seg(p, (a[0], a[1]), (b[0], b[1])) <= tol)
        }
    } else {
        false
    }
}

fn hit_item(it: &Item, p: P, tol: f32) -> bool {
    let pts = world_points(it);
    if item_is_open(it) {
        let r = (it.line_w as f32 / 2.).max(2.) + tol;
        pts.windows(2).any(|s| dist_seg(p, s[0], s[1]) <= r)
    } else if in_poly(p, &pts) {
        true
    } else {
        pts.iter()
            .zip(pts.iter().cycle().skip(1))
            .any(|(a, b)| dist_seg(p, *a, *b) <= tol)
    }
}

fn handle_points(it: &Item, zoom: f32) -> Vec<(Handle, P)> {
    let c = it.center();
    let (hw, hh) = (it.w / 2., it.h / 2.);
    let mut out = Vec::new();
    // Groups have no rotate handle; text boxes do, like Canva and
    // Illustrator. Text rotation is persisted on the item and exported.
    let no_rotate = it.kind == Kind::Group;
    if !no_rotate {
        out.push((
            Handle::Rotate,
            rotate((c.0, c.1 - hh - 34. / zoom), c, it.rot),
        ));
    }
    let dirs: [(i8, i8); 8] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
    ];
    for (sx, sy) in dirs {
        // Text and groups skip the edge (non-corner) handles.
        if matches!(it.kind, Kind::Text | Kind::Group) && sx == 0 {
            continue;
        }
        let p = (c.0 + sx as f32 * hw, c.1 + sy as f32 * hh);
        out.push((Handle::Size(sx, sy), rotate(p, c, it.rot)));
    }
    out
}

/// Rough text box height: wraps by an average glyph width.
fn fit_text(it: &mut Item) {
    let f = it.font as f32;
    let per_line = (it.w / (f * 0.52)).floor().max(1.);
    let lines: f32 = it
        .text
        .split('\n')
        .map(|l| (l.chars().count() as f32 / per_line).ceil().max(1.))
        .sum();
    it.h = lines * f * it.line_height + 4.;
}

// ------------------------------------------------------------ colour maths --

fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.,
    }
    .into()
}

/// Like `mix` but also interpolates alpha — used by fade-out gradients
/// where the end colour is transparent.
fn mix_alpha(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into()
}

fn tuned(t: &Tune, hex: u32) -> Hsla {
    let mut c: Hsla = rgb(hex).into();
    match t.look {
        Look::Original => {}
        Look::Vivid => c.s = (c.s * 1.35).min(1.),
        Look::Soft => {
            c.s *= 0.7;
            c.l = c.l * 0.8 + 0.2;
        }
        Look::Mono => c.s = 0.,
        Look::Warm => c = mix(c, color(0xff9a3c), 0.22),
    }
    c.l = (c.l + t.b as f32 / 100. * 0.3).clamp(0., 1.);
    c.h = (c.h + t.h as f32 / 360.).rem_euclid(1.);
    c.s = (c.s * (1. + t.s as f32 / 100.)).clamp(0., 1.);
    c
}

fn item_color(it: &Item, hex: u32) -> Hsla {
    tuned(&it.tune, hex).opacity(it.opacity as f32 / 100.)
}

fn hex_string(c: Hsla) -> String {
    let c: Rgba = c.into();
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

/// Shortens a label to at most `max` characters, appending an ellipsis
/// when it was cut. Used by the object tree so long names cannot push
/// the row's buttons out of the panel.
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

// ------------------------------------------------- images & project files --

/// Standard base64 (RFC 4648, padded) — used for embedded image data in
/// exported SVGs and saved project files.
const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let n = ((chunk[0] as u32) << 16) | ((b1 as u32) << 8) | b2 as u32;
        out.push(B64_CHARS[((n >> 18) & 63) as usize] as char);
        out.push(B64_CHARS[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_CHARS[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_CHARS[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a') as u32 + 26),
            b'0'..=b'9' => Some((c - b'0') as u32 + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    let mut i = 0;
    while i < clean.len() {
        if clean.len() - i < 2 {
            return None;
        }
        let a = val(clean[i])?;
        let b = val(clean[i + 1])?;
        let c = if i + 2 < clean.len() && clean[i + 2] != b'=' {
            Some(val(clean[i + 2])?)
        } else {
            None
        };
        let d = if i + 3 < clean.len() && clean[i + 3] != b'=' {
            Some(val(clean[i + 3])?)
        } else {
            None
        };
        let n = (a << 18) | (b << 12) | (c.unwrap_or(0) << 6) | d.unwrap_or(0);
        out.push((n >> 16) as u8);
        if c.is_some() {
            out.push((n >> 8) as u8);
        }
        if d.is_some() {
            out.push(n as u8);
        }
        i += 4;
    }
    Some(out)
}

/// One imported image. `pixels` (current, possibly edited) is the source of
/// truth; `bytes` keeps the original file data for "Reset image". Assets are
/// referenced by id from items, shared between duplicates and saved into
/// project files.
#[derive(Clone)]
struct ImageAsset {
    id: u32,
    name: String,
    bytes: Vec<u8>,
    w: u32,
    h: u32,
    pixels: Option<RgbaImage>,
    texture: Option<Arc<RenderImage>>,
}

/// One-click image edits applied to the selected image item's asset.
#[derive(Clone, Copy, PartialEq)]
enum ImageOp {
    Rotate90,
    Rotate270,
    FlipH,
    FlipV,
    Grayscale,
    Sepia,
    Invert,
    Brighten,
    Darken,
    ContrastUp,
    ContrastDown,
    HueShift,
    /// Two-tone poster look: luminance is mapped onto a gradient between
    /// the item's fill (shadows) and gradient end (highlights).
    Duotone,
    /// Film-grain noise overlay for textured, print-look posters.
    Grain,
    Reset,
    ApplyCrop,
}

/// Wraps decoded pixels in the GPUI texture type used by `img()`.
/// NOTE: if your GPUI version predates the standalone 0.3.0 release and this
/// fails to compile, check that `image` in your Cargo.toml matches the
/// version your gpui uses (`cargo tree -i image`).
fn texture_from_pixels(pixels: &RgbaImage) -> Option<Arc<RenderImage>> {
    if pixels.width() == 0 || pixels.height() == 0 {
        return None;
    }
    // GPUI's RenderImage upload format is BGRA, while image::RgbaImage is
    // RGBA. Keep the asset pixels in their original RGBA form and convert
    // only this display copy so imports and exports retain their exact data.
    let mut bgra = pixels.clone();
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    let frame = Frame::new(bgra);
    Some(Arc::new(RenderImage::new(SmallVec::from_elem(frame, 1))))
}

fn decode_image_bytes(bytes: &[u8]) -> Result<RgbaImage, String> {
    let decoded = image::load_from_memory(bytes).map_err(|e| format!("{e}"))?;
    Ok(decoded.to_rgba8())
}

fn rasterize_rgba(svg: &str, src_w: f32, src_h: f32, scale: f32) -> Result<RgbaImage, String> {
    let options = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_str(svg, &options, &resolvers)
        .map_err(|e| format!("SVG parse failed: {e}"))?;
    let w = ((src_w * scale).ceil() as u32).max(1);
    let h = ((src_h * scale).ceil() as u32).max(1);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)
        .ok_or_else(|| "Failed to allocate the render buffer".to_string())?;
    let transform =
        resvg::tiny_skia::Transform::from_scale(w as f32 / src_w.max(1.), h as f32 / src_h.max(1.));
    let _ = resvg::render(&tree, transform, &mut pixmap.as_mut());
    RgbaImage::from_raw(w, h, pixmap.data().to_vec())
        .ok_or_else(|| "Rendered buffer size mismatch".to_string())
}

fn png_bytes(rgba: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(rgba.clone())
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(out)
}

/// JPEG has no alpha channel, so pixels are composited over white first.
fn jpeg_bytes(rgba: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut rgb = image::RgbImage::new(rgba.width(), rgba.height());
    for (x, y, p) in rgba.enumerate_pixels() {
        let a = p.0[3] as f32 / 255.;
        let mix = |c: u8| (c as f32 * a + 255. * (1. - a)).round() as u8;
        rgb.put_pixel(x, y, image::Rgb([mix(p.0[0]), mix(p.0[1]), mix(p.0[2])]));
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(rgb)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Jpeg)
        .map_err(|e| format!("JPEG encode failed: {e}"))?;
    Ok(out)
}

fn sepia_filter(src: RgbaImage) -> RgbaImage {
    let mut out = RgbaImage::new(src.width(), src.height());
    for (x, y, p) in src.enumerate_pixels() {
        let (r, g, b) = (p.0[0] as f32, p.0[1] as f32, p.0[2] as f32);
        out.put_pixel(
            x,
            y,
            image::Rgba([
                (0.393 * r + 0.769 * g + 0.189 * b).min(255.) as u8,
                (0.349 * r + 0.686 * g + 0.168 * b).min(255.) as u8,
                (0.272 * r + 0.534 * g + 0.131 * b).min(255.) as u8,
                p.0[3],
            ]),
        );
    }
    out
}

/// Maps each pixel's luminance onto a two-colour ramp — the duotone
/// poster treatment (e.g. the deep-purple/red sculpture look).
fn duotone_filter(src: RgbaImage, dark: [u8; 3], light: [u8; 3]) -> RgbaImage {
    let mut out = RgbaImage::new(src.width(), src.height());
    for (x, y, p) in src.enumerate_pixels() {
        let t = (p.0[0] as f32 * 0.299 + p.0[1] as f32 * 0.587 + p.0[2] as f32 * 0.114) / 255.;
        let mix = |a: u8, b: u8| a as f32 + (b as f32 - a as f32) * t;
        out.put_pixel(
            x,
            y,
            image::Rgba([
                mix(dark[0], light[0]).round() as u8,
                mix(dark[1], light[1]).round() as u8,
                mix(dark[2], light[2]).round() as u8,
                p.0[3],
            ]),
        );
    }
    out
}

/// Adds monochrome film grain with a small deterministic xorshift PRNG
/// (no external rand dependency, and the same image always grains the
/// same way, which keeps exports reproducible).
fn grain_filter(src: RgbaImage, amount: i32) -> RgbaImage {
    let mut out = RgbaImage::new(src.width(), src.height());
    let mut state = 0x9E3779B9u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let a = amount.clamp(0, 40) as i32;
    for (x, y, p) in src.enumerate_pixels() {
        let n = (next() % (2 * a as u64 + 1)) as i32 - a;
        let clamp = |v: i32| v.clamp(0, 255) as u8;
        out.put_pixel(
            x,
            y,
            image::Rgba([
                clamp(p.0[0] as i32 + n),
                clamp(p.0[1] as i32 + n),
                clamp(p.0[2] as i32 + n),
                p.0[3],
            ]),
        );
    }
    out
}

// ─────────────────────────────────────────────── project XML (".studio") ──

/// A minimal, tolerant XML node: tag name, attributes, direct text and
/// children. Only the subset Studio writes is parsed.
struct XmlNode {
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn attr_f(&self, key: &str, default: f32) -> f32 {
        self.attr(key)
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(default)
    }
    fn attr_i(&self, key: &str, default: i32) -> i32 {
        self.attr(key)
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(default)
    }
    fn attr_u(&self, key: &str, default: u32) -> u32 {
        self.attr(key)
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(default)
    }
    fn attr_b(&self, key: &str) -> bool {
        self.attr(key)
            .map(|v| v == "1" || v == "true")
            .unwrap_or(false)
    }
    fn attr_hex(&self, key: &str, default: u32) -> u32 {
        self.attr(key)
            .and_then(|v| u32::from_str_radix(v.trim_start_matches('#'), 16).ok())
            .unwrap_or(default)
    }
    fn attr_opt_u(&self, key: &str) -> Option<u32> {
        let v = self.attr(key)?;
        if v.is_empty() {
            None
        } else {
            v.parse::<u32>().ok()
        }
    }
    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.name == name)
    }
    fn children(&self, name: &str) -> Vec<&XmlNode> {
        self.children.iter().filter(|c| c.name == name).collect()
    }
}

fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find(';').unwrap_or(0);
        if end > 1 && end <= 10 {
            let ent = &tail[1..end];
            let c = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => {
                    if let Some(hex) = ent.strip_prefix("#x") {
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    } else if let Some(dec) = ent.strip_prefix('#') {
                        dec.parse::<u32>().ok().and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(c) = c {
                out.push(c);
                rest = &tail[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

/// Finds the `>` that ends a tag, ignoring `>` inside quoted attributes.
fn find_tag_close(s: &str, from: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = from;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let c = bytes[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == b'"' || c == b'\'' {
                    quote = Some(c);
                } else if c == b'>' {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_xml(s: &str) -> Option<XmlNode> {
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;
    let mut i = 0;
    while i < s.len() {
        if s[i..].starts_with('<') {
            if s[i..].starts_with("<!--") {
                i = s[i..].find("-->").map(|k| i + k + 3).unwrap_or(s.len());
                continue;
            }
            if s[i..].starts_with("<?") || s[i..].starts_with("<!") {
                i = s[i..].find('>').map(|k| i + k + 1).unwrap_or(s.len());
                continue;
            }
            let close = find_tag_close(s, i)?;
            let inner = s[i + 1..close].to_string();
            if let Some(name) = inner.strip_prefix('/') {
                // Closing tag: pop and attach.
                let node = stack.pop()?;
                if node.name != name.trim() {
                    return None;
                }
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = Some(node),
                }
                i = close + 1;
            } else {
                let self_closing = inner.ends_with('/');
                let inner = inner.trim_end_matches('/').trim().to_string();
                let mut parts = inner.splitn(2, char::is_whitespace);
                let name = parts.next().unwrap_or("").to_string();
                let attr_str = parts.next().unwrap_or("").to_string();
                let mut node = XmlNode {
                    name,
                    attrs: Vec::new(),
                    text: String::new(),
                    children: Vec::new(),
                };
                let mut a = attr_str.as_str();
                while let Some(eq) = a.find('=') {
                    let key = a[..eq].trim().to_string();
                    if key.is_empty() {
                        break;
                    }
                    let rest = a[eq + 1..].trim_start();
                    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'');
                    if let Some(q) = quote {
                        let open = rest.char_indices().next().map(|(k, _)| k).unwrap_or(0);
                        let scan = &rest[open + q.len_utf8()..];
                        if let Some(off) = scan.find(q.to_string().as_str()) {
                            let vstart = open + q.len_utf8();
                            let vend = vstart + off;
                            node.attrs.push((key, xml_unescape(&rest[vstart..vend])));
                            a = &rest[vend + q.len_utf8()..];
                            continue;
                        }
                    }
                    break;
                }
                if self_closing {
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(node),
                        None => root = Some(node),
                    }
                } else {
                    stack.push(node);
                }
                i = close + 1;
            }
        } else {
            let end = s[i..].find('<').map(|k| i + k).unwrap_or(s.len());
            let text = xml_unescape(&s[i..end]);
            if let Some(parent) = stack.last_mut() {
                parent.text.push_str(&text);
            }
            i = end;
        }
    }
    root
}

fn b01(v: bool) -> u8 {
    if v { 1 } else { 0 }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Rect => "Rect",
        Kind::Ellipse => "Ellipse",
        Kind::Triangle => "Triangle",
        Kind::Diamond => "Diamond",
        Kind::Star => "Star",
        Kind::Hexagon => "Hexagon",
        Kind::Heart => "Heart",
        Kind::Arrow => "Arrow",
        Kind::Cross => "Cross",
        Kind::Cloud => "Cloud",
        Kind::Parallelogram => "Parallelogram",
        Kind::Trapezoid => "Trapezoid",
        Kind::Pentagon => "Pentagon",
        Kind::Octagon => "Octagon",
        Kind::Speech => "Speech",
        Kind::Wave => "Wave",
        Kind::Semicircle => "Semicircle",
        Kind::Blob => "Blob",
        Kind::Line => "Line",
        Kind::Draw => "Draw",
        Kind::Text => "Text",
        Kind::Image => "Image",
        Kind::Group => "Group",
    }
}

fn kind_from_name(s: &str) -> Option<Kind> {
    Some(match s {
        "Rect" => Kind::Rect,
        "Ellipse" => Kind::Ellipse,
        "Triangle" => Kind::Triangle,
        "Diamond" => Kind::Diamond,
        "Star" => Kind::Star,
        "Hexagon" => Kind::Hexagon,
        "Heart" => Kind::Heart,
        "Arrow" => Kind::Arrow,
        "Cross" => Kind::Cross,
        "Cloud" => Kind::Cloud,
        "Parallelogram" => Kind::Parallelogram,
        "Trapezoid" => Kind::Trapezoid,
        "Pentagon" => Kind::Pentagon,
        "Octagon" => Kind::Octagon,
        "Speech" => Kind::Speech,
        "Wave" => Kind::Wave,
        "Semicircle" => Kind::Semicircle,
        "Blob" => Kind::Blob,
        "Line" => Kind::Line,
        "Draw" => Kind::Draw,
        "Text" => Kind::Text,
        "Image" => Kind::Image,
        "Group" => Kind::Group,
        _ => return None,
    })
}

fn align_name(a: TextAlign) -> &'static str {
    match a {
        TextAlign::Left => "Left",
        TextAlign::Center => "Center",
        TextAlign::Right => "Right",
    }
}

fn tool_name(t: Tool) -> &'static str {
    match t {
        Tool::Select => "Select",
        Tool::Shapes => "Shapes",
        Tool::Text => "Text",
        Tool::Draw => "Draw",
        Tool::Pen => "Pen",
        Tool::Hand => "Hand",
        Tool::Tune => "Tune",
        Tool::Canvas => "Canvas",
    }
}

fn tool_from_name(s: &str) -> Option<Tool> {
    Some(match s {
        "Select" => Tool::Select,
        "Shapes" => Tool::Shapes,
        "Text" => Tool::Text,
        "Draw" => Tool::Draw,
        "Pen" => Tool::Pen,
        "Hand" => Tool::Hand,
        "Tune" => Tool::Tune,
        "Canvas" => Tool::Canvas,
        _ => return None,
    })
}

fn look_from_name(s: &str) -> Look {
    match s {
        "Vivid" => Look::Vivid,
        "Soft" => Look::Soft,
        "Mono" => Look::Mono,
        "Warm" => Look::Warm,
        _ => Look::Original,
    }
}

/// Serialises one item to project XML.
fn item_to_xml(it: &Item) -> String {
    let mut s = format!(
        "<item id='{}' kind='{}' closed='{}' x='{:.2}' y='{:.2}' w='{:.2}' h='{:.2}' rot='{:.3}' fill='#{:06x}' gradientTo='#{:06x}' gradient='{}' gradKind='{}' gradAngle='{}' gradFade='{}' outline='#{:06x}' lineW='{}' opacity='{}' radius='{}' fontFamily='{}' font='{}' bold='{}' italic='{}' underline='{}' strike='{}' align='{}' lineHeight='{:.3}' letterSpacing='{:.3}' look='{}' tuneB='{}' tuneH='{}' tuneS='{}' locked='{}' hidden='{}' parent='{}' imageId='{}' cropL='{:.3}' cropT='{:.3}' cropR='{:.3}' cropB='{:.3}' shadow='{}' shadowColor='#{:06x}' shadowBlur='{}' shadowDx='{}' shadowDy='{}'>",
        it.id,
        kind_name(it.kind),
        b01(it.closed),
        it.x,
        it.y,
        it.w,
        it.h,
        it.rot,
        it.fill,
        it.gradient_to,
        b01(it.gradient),
        it.gradient_kind.name(),
        it.gradient_angle,
        b01(it.gradient_fade),
        it.outline,
        it.line_w,
        it.opacity,
        it.radius,
        escape_xml(&it.font_family),
        it.font,
        b01(it.bold),
        b01(it.italic),
        b01(it.underline),
        b01(it.strikethrough),
        align_name(it.align),
        it.line_height,
        it.letter_spacing,
        it.tune.look.label(),
        it.tune.b,
        it.tune.h,
        it.tune.s,
        b01(it.locked),
        b01(it.hidden),
        it.parent.map(|p| p.to_string()).unwrap_or_default(),
        it.image_id.map(|p| p.to_string()).unwrap_or_default(),
        it.image_crop.0,
        it.image_crop.1,
        it.image_crop.2,
        it.image_crop.3,
        b01(it.shadow),
        it.shadow_color,
        it.shadow_blur,
        it.shadow_dx,
        it.shadow_dy,
    );
    if let Some(n) = &it.name {
        s.push_str(&format!("<name>{}</name>", escape_xml(n)));
    }
    if !it.text.is_empty() {
        s.push_str(&format!("<text>{}</text>", escape_xml(&it.text)));
    }
    if !it.pts.is_empty() {
        let pts: Vec<String> = it
            .pts
            .iter()
            .map(|p| format!("{:.4},{:.4}", p.0, p.1))
            .collect();
        s.push_str(&format!("<pts>{}</pts>", pts.join(" ")));
    }
    if !it.text_spans.is_empty() {
        s.push_str("<spans>");
        for sp in &it.text_spans {
            s.push_str(&format!(
                "<s start='{}' end='{}' bold='{}' italic='{}' underline='{}' strike='{}' color='{}'/>",
                sp.start,
                sp.end,
                b01(sp.bold),
                b01(sp.italic),
                b01(sp.underline),
                b01(sp.strikethrough),
                sp.color.map(|c| format!("#{:06x}", c)).unwrap_or_default(),
            ));
        }
        s.push_str("</spans>");
    }
    s.push_str("</item>");
    s
}

/// Rebuilds an item from project XML.
fn item_from_xml(n: &XmlNode) -> Result<Item, String> {
    let kind = kind_from_name(n.attr("kind").unwrap_or("Rect"))
        .ok_or_else(|| "Unknown item kind".to_string())?;
    let align = match n.attr("align") {
        Some("Center") => TextAlign::Center,
        Some("Right") => TextAlign::Right,
        _ => TextAlign::Left,
    };
    let look = look_from_name(n.attr("look").unwrap_or("Original"));
    let mut it = Item::new(
        kind,
        n.attr_f("x", 0.),
        n.attr_f("y", 0.),
        n.attr_f("w", 100.),
        n.attr_f("h", 100.),
        n.attr_hex("fill", INK),
    );
    it.id = n.attr_u("id", 0);
    it.closed = n.attr_b("closed");
    it.rot = n.attr_f("rot", 0.);
    it.gradient_to = n.attr_hex("gradientTo", WHITE);
    it.gradient = n.attr_b("gradient");
    it.gradient_kind = GradKind::from_name(n.attr("gradKind").unwrap_or("Linear"));
    it.gradient_angle = n.attr_i("gradAngle", 135).rem_euclid(360);
    it.gradient_fade = n.attr_b("gradFade");
    it.shadow = n.attr_b("shadow");
    it.shadow_color = n.attr_hex("shadowColor", 0x2b1d3f);
    it.shadow_blur = n.attr_i("shadowBlur", 16).clamp(0, 80);
    it.shadow_dx = n.attr_i("shadowDx", 0).clamp(-40, 40);
    it.shadow_dy = n.attr_i("shadowDy", 10).clamp(-40, 40);
    it.outline = n.attr_hex("outline", INK);
    it.line_w = n.attr_i("lineW", 0);
    it.opacity = n.attr_i("opacity", 100).clamp(0, 100);
    it.radius = n.attr_i("radius", 0).clamp(0, 100);
    it.font_family = n.attr("fontFamily").unwrap_or(".SystemUIFont").to_string();
    it.font = n.attr_i("font", 48).clamp(8, 400);
    it.bold = n.attr_b("bold");
    it.italic = n.attr_b("italic");
    it.underline = n.attr_b("underline");
    it.strikethrough = n.attr_b("strike");
    it.align = align;
    it.line_height = n.attr_f("lineHeight", 1.3).clamp(0.5, 4.);
    it.letter_spacing = n.attr_f("letterSpacing", 0.);
    it.tune = Tune {
        b: n.attr_i("tuneB", 0),
        h: n.attr_i("tuneH", 0),
        s: n.attr_i("tuneS", 0),
        look,
    };
    it.locked = n.attr_b("locked");
    it.hidden = n.attr_b("hidden");
    it.parent = n.attr_opt_u("parent");
    it.image_id = n.attr_opt_u("imageId");
    it.image_crop = (
        n.attr_f("cropL", 0.).clamp(0., 0.98),
        n.attr_f("cropT", 0.).clamp(0., 0.98),
        n.attr_f("cropR", 0.).clamp(0., 0.98),
        n.attr_f("cropB", 0.).clamp(0., 0.98),
    );
    if let Some(name_node) = n.child("name") {
        let nm = name_node.text.trim();
        if !nm.is_empty() {
            it.name = Some(nm.to_string());
        }
    }
    if let Some(text_node) = n.child("text") {
        it.text = text_node.text.clone();
    }
    if let Some(pts_node) = n.child("pts") {
        it.pts = pts_node
            .text
            .split_whitespace()
            .filter_map(|pair| {
                let mut kv = pair.split(',');
                let a = kv.next().and_then(|v| v.parse::<f32>().ok())?;
                let b = kv.next().and_then(|v| v.parse::<f32>().ok())?;
                Some((a, b))
            })
            .collect();
    }
    if let Some(spans_node) = n.child("spans") {
        let len = it.text.len();
        it.text_spans = spans_node
            .children("s")
            .iter()
            .map(|s| TextSpan {
                start: (s.attr_u("start", 0) as usize).min(len),
                end: (s.attr_u("end", 0) as usize).min(len),
                bold: s.attr_b("bold"),
                italic: s.attr_b("italic"),
                underline: s.attr_b("underline"),
                strikethrough: s.attr_b("strike"),
                color: s.attr("color").and_then(|c| {
                    (!c.is_empty())
                        .then(|| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
                        .flatten()
                }),
            })
            .filter(|s| s.start < s.end)
            .collect();
    }
    Ok(it)
}

#[derive(Clone, Copy, PartialEq)]
enum ExportFormat {
    Svg,
    Png,
    Jpg,
}

impl ExportFormat {
    fn label(self) -> &'static str {
        match self {
            ExportFormat::Svg => "SVG image",
            ExportFormat::Png => "PNG image",
            ExportFormat::Jpg => "JPEG image",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            ExportFormat::Svg => "svg",
            ExportFormat::Png => "png",
            ExportFormat::Jpg => "jpg",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ExportScope {
    Page,
    Selection,
    Region,
}

fn sanitize_file_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "untitled-design".to_string();
    }
    trimmed
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect()
}

// ----------------------------------------------------------------- editor --

struct Editor {
    doc: Doc,
    /// Open `.studio` documents. Each tab owns an independent document snapshot.
    tabs: Vec<StudioTab>,
    active_tab: usize,
    tab_path: Option<PathBuf>,
    /// Shared performance runtime for scene snapshots, caches, queues and jobs.
    runtime: perf_runtime::PerfRuntime,
    steps: Vec<Step>,
    cursor: usize,
    selected: Option<u32>,
    /// Multi-selection set used alongside `selected` for marquee + shift-click.
    /// When non-empty, `selected` holds the most-recently-picked id (the
    /// "primary" of the set, used by the property panel and align actions).
    selected_set: Vec<u32>,
    next_id: u32,
    tool: Tool,
    shape_idx: usize,
    color: u32,
    brush: i32,
    drag: Drag,
    draft: Vec<P>,
    /// Anchor points and Bézier handles for the in-progress Pen path.
    pen_points: Vec<PenPoint>,
    /// Last pointer location in page coordinates, used for pen close feedback.
    pointer_page: Option<P>,
    guides: Vec<Guide>,
    editing: Option<u32>,
    /// Character index of the text caret inside the edited element.
    caret: usize,
    /// Character-index selection while editing: (start, end), end exclusive.
    text_selection: Option<(usize, usize)>,
    text_selecting: bool,
    text_selection_anchor: usize,
    /// When set, the next character typed replaces the text (used the first
    /// time a freshly-added text box is typed into).
    replace_on_type: bool,
    clipboard: Option<Item>,
    zoom: f32,
    fit: bool,
    pan: P,
    vp_seen: P,
    scale: f32,
    notice: Option<String>,
    /// Right-click context menu state.
    menu: Option<ContextMenu>,
    /// In-progress rename in the object tree.
    rename: Option<Rename>,
    /// Search filter for the object tree.
    object_filter: String,
    /// When true, keystrokes go to `object_filter` instead of being
    /// interpreted as tool shortcuts.
    filtering: bool,
    /// Set by a context-menu item's `on_mouse_down` so that the root
    /// `pointer_down` (which fires afterwards because events bubble)
    /// knows the click was already handled and shouldn't also start a
    /// canvas drag. Reset to false at the start of every `pointer_down`.
    menu_actioned: bool,
    /// Set of group ids whose children are currently shown in the
    /// object tree. Groups not in this set are collapsed. Godot's
    /// scene tree uses the same expand/collapse model.
    expanded: HashSet<u32>,
    /// Cached list of font families available on the system. Loaded
    /// once at startup so the font dropdown doesn't re-enumerate fonts
    /// on every render — that was causing the lag the user reported.
    font_cache: Vec<String>,
    /// Filter text for the font dropdown. When non-empty, only fonts
    /// whose name contains this string (case-insensitive) are shown.
    font_filter: String,
    /// Whether the font dropdown is currently open.
    font_dropdown_open: bool,
    /// ColorPickerState entities for the fill / outline / background /
    /// text-colour pickers. Created lazily in `render()` because
    /// `ColorPickerState::new` requires a `Window` (not available in
    /// `Editor::new`). Each picker is an Entity so its state (open/
    /// closed, current value, hex input) persists across renders and
    /// the user can type a hex code or use the HSLA sliders + wheel.
    fill_color_state: Option<Entity<ColorPickerState>>,
    outline_color_state: Option<Entity<ColorPickerState>>,
    bg_color_state: Option<Entity<ColorPickerState>>,
    text_color_state: Option<Entity<ColorPickerState>>,
    shadow_color_state: Option<Entity<ColorPickerState>>,
    /// Whether the inspector panel should show object properties.
    /// Only set true when the user **double-clicks** an object on the
    /// canvas. Selecting an object on the canvas or in the scene tree does
    /// NOT open the inspector — the active tool panel (Shapes, Text, Draw,
    /// etc.) stays visible. Cleared on Escape or when the selection is cleared.
    inspector_open: bool,
    /// Figma-style layout grid visibility. This is view state, not document
    /// content, so it does not participate in undo/redo or SVG export.
    show_grid: bool,
    /// Grow the page when objects reach its right or bottom edge.
    auto_canvas: bool,
    /// Active inline editor for a canvas width/height value.
    canvas_dimension_editing: Option<CanvasDimension>,
    canvas_dimension_buf: String,
    canvas_dimension_replace: bool,
    canvas_dimension_start: f32,
    /// The embedded Zed-style TextEditor entity for the text item currently
    /// being edited. Created by `start_edit` on double-click; removed by
    /// `finish_edit`. While active it owns all keyboard input (movement,
    /// selection, clipboard, undo/redo, IME) through its own key bindings
    /// and EntityInputHandler.
    text_editor: Option<Entity<text_editor::TextEditor>>,
    /// Set when a typography param (font size, line height, letter
    /// spacing) changes via a slider while a text item is being edited.
    /// The next render() calls sync_editor_style to push the new style
    /// into the embedded TextEditor, then clears the flag.
    editor_style_dirty: bool,
    /// When set, the next render() refocuses the embedded text editor
    /// (toolbar interactions take focus while text is being edited).
    refocus_editor: bool,
    /// A freshly-added text item whose editing session starts on the
    /// next render() (render has the Window the editor needs).
    pending_edit: Option<u32>,
    /// Imported images referenced by Kind::Image items.
    image_assets: Vec<ImageAsset>,
    next_image_id: u32,
    /// Project display name, editable in the top bar and used as the
    /// default file name for saves and exports.
    project_name: String,
    name_editing: bool,
    name_buf: String,
    /// The Export button's dropdown menu.
    export_menu_open: bool,
    /// Inspector export scope: true = selected objects, false = region.
    export_scope_objects: bool,
    /// Rectangle export region in page coordinates, if drawn.
    export_region: Option<(P, P)>,
    /// When true the next canvas drag defines the export region instead
    /// of a marquee selection.
    export_region_active: bool,
    /// Widths of the two docked panels, in screen pixels. Dragged via the
    /// splitters between the panels and the canvas (Illustrator-style).
    left_w: f32,
    right_w: f32,
    /// Which collapsible inspector sections are open (keys are the
    /// section names shown in the UI).
    open_sections: HashSet<&'static str>,
    viewport: Rc<Cell<Bounds<Pixels>>>,
    page_bounds: Rc<Cell<Bounds<Pixels>>>,
    tracks: Vec<Rc<Cell<Bounds<Pixels>>>>,
    focus: FocusHandle,
    focused: bool,
}

impl Editor {
    fn new(cx: &mut Context<Self>) -> Self {
        let doc = Doc {
            items: Vec::new(),
            page_w: 1080.,
            page_h: 1080.,
            bg: WHITE,
        };
        let mut editor = Self {
            tabs: Vec::new(),
            active_tab: 0,
            tab_path: None,
            runtime: perf_runtime::PerfRuntime::new(),
            steps: vec![Step {
                label: "Blank design".to_string(),
                doc: doc.clone(),
            }],
            doc,
            cursor: 0,
            selected: None,
            selected_set: Vec::new(),
            next_id: 1,
            tool: Tool::Select,
            shape_idx: 0,
            color: 0x6366f1,
            brush: 8,
            drag: Drag::None,
            draft: Vec::new(),
            pen_points: Vec::new(),
            pointer_page: None,
            guides: Vec::new(),
            editing: None,
            caret: 0,
            text_selection: None,
            text_selecting: false,
            text_selection_anchor: 0,
            replace_on_type: false,
            clipboard: None,
            zoom: 0.5,
            fit: true,
            pan: (0., 0.),
            vp_seen: (-1., -1.),
            scale: 1.,
            notice: None,
            menu: None,
            rename: None,
            object_filter: String::new(),
            filtering: false,
            menu_actioned: false,
            expanded: HashSet::new(),
            // Fonts are loaded lazily on first render of the text
            // inspector. We store the result here so it's only fetched
            // once (see `load_fonts_if_needed`).
            font_cache: Vec::new(),
            font_filter: String::new(),
            font_dropdown_open: false,
            // ColorPickerState entities are created lazily in render()
            // because ColorPickerState::new requires a Window.
            fill_color_state: None,
            outline_color_state: None,
            bg_color_state: None,
            text_color_state: None,
            shadow_color_state: None,
            inspector_open: false,
            show_grid: true,
            auto_canvas: true,
            canvas_dimension_editing: None,
            canvas_dimension_buf: String::new(),
            canvas_dimension_replace: false,
            canvas_dimension_start: 0.,
            text_editor: None,
            editor_style_dirty: false,
            refocus_editor: false,
            pending_edit: None,
            image_assets: Vec::new(),
            next_image_id: 1,
            project_name: "Untitled design".to_string(),
            name_editing: false,
            name_buf: String::new(),
            export_menu_open: false,
            export_scope_objects: true,
            export_region: None,
            export_region_active: false,
            left_w: 290.,
            right_w: 340.,
            open_sections: HashSet::from([
                "fill",
                "font",
                "typography",
                "effects",
                "filters",
                "crop",
            ]),
            viewport: Rc::new(Cell::new(Bounds::default())),
            page_bounds: Rc::new(Cell::new(Bounds::default())),
            tracks: (0..Param::COUNT)
                .map(|_| Rc::new(Cell::new(Bounds::default())))
                .collect(),
            focus: cx.focus_handle(),
            focused: false,
        };
        editor.tabs.push(editor.capture_tab());
        editor
    }

    fn u(&self, v: f32) -> Pixels {
        px((v * self.scale).round())
    }

    fn capture_tab(&self) -> StudioTab {
        StudioTab {
            path: self.tab_path.clone(),
            project_name: self.project_name.clone(),
            doc: self.doc.clone(),
            steps: self.steps.clone(),
            cursor: self.cursor,
            image_assets: self.image_assets.clone(),
            next_id: self.next_id,
            next_image_id: self.next_image_id,
            zoom: self.zoom,
            fit: self.fit,
            pan: self.pan,
            show_grid: self.show_grid,
            tool: self.tool,
            expanded: self.expanded.clone(),
            selected: self.selected,
            selected_set: self.selected_set.clone(),
            auto_canvas: self.auto_canvas,
        }
    }

    fn apply_tab(&mut self, tab: StudioTab) {
        self.tab_path = tab.path;
        self.project_name = tab.project_name;
        self.doc = tab.doc;
        self.steps = tab.steps;
        self.cursor = tab.cursor.min(self.steps.len().saturating_sub(1));
        self.image_assets = tab.image_assets;
        self.next_id = tab.next_id;
        self.next_image_id = tab.next_image_id;
        self.zoom = tab.zoom;
        self.fit = tab.fit;
        self.pan = tab.pan;
        self.show_grid = tab.show_grid;
        self.tool = tab.tool;
        self.expanded = tab.expanded;
        self.selected = tab.selected;
        self.selected_set = tab.selected_set;
        self.auto_canvas = tab.auto_canvas;
        self.editing = None;
        self.text_editor = None;
        self.pending_edit = None;
        self.rename = None;
        self.menu = None;
        self.export_menu_open = false;
        self.export_region = None;
        self.export_region_active = false;
        self.notice = None;
        self.runtime.set_tool(perf_tool(self.tool));
        self.rebuild_perf_indices();
    }

    fn sync_active_tab(&mut self) {
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = self.capture_tab();
        }
    }

    fn switch_tab(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        self.sync_active_tab();
        let target = self.tabs[index].clone();
        self.active_tab = index;
        self.apply_tab(target);
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return;
        }
        self.sync_active_tab();
        self.tabs.remove(index);
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        } else if index < self.active_tab {
            self.active_tab -= 1;
        }
        let target = self.tabs[self.active_tab].clone();
        self.apply_tab(target);
    }

    fn clear_canvas_selection(&mut self) {
        if self.editing.is_some() {
            self.finish_edit();
        }
        self.selected = None;
        self.selected_set.clear();
        self.inspector_open = false;
        self.rename = None;
        self.menu = None;
    }

    // ----- lookups -----

    fn selected_item(&self) -> Option<&Item> {
        let id = self.selected?;
        if let Some(index) = self.runtime.index_of(id) {
            if self.doc.items.get(index).map(|item| item.id) == Some(id) {
                return self.doc.items.get(index);
            }
        }
        self.doc.items.iter().find(|i| i.id == id)
    }

    fn item_mut(&mut self, id: u32) -> Option<&mut Item> {
        self.doc.items.iter_mut().find(|i| i.id == id)
    }

    fn cached_points(&self, it: &Item) -> Arc<Vec<[f32; 2]>> {
        let version = self.runtime.version(it.id);
        self.runtime.cached_geometry(it.id, version, |buffer| {
            for point in world_points(it) {
                buffer.push([point.0, point.1]);
            }
        })
    }

    fn to_page(&self, pos: Point<Pixels>) -> P {
        let b = self.page_bounds.get();
        (
            f32::from(pos.x - b.origin.x) / self.zoom,
            f32::from(pos.y - b.origin.y) / self.zoom,
        )
    }

    // ----- performance indices -----

    fn perf_entries(&self) -> Vec<perf_runtime::SceneEntry> {
        self.doc
            .items
            .iter()
            .map(|it| {
                let (x0, y0, x1, y1) = bounds_of(&world_points(it));
                let mut lite = perf_kit::ItemLite::new(it.id, it.x, it.y);
                lite.w = it.w;
                lite.h = it.h;
                lite.fill = it.fill;
                lite.parent = it.parent;
                perf_runtime::SceneEntry {
                    item: lite,
                    bounds: perf_kit::BvhAabb::new(x0, y0, x1, y1),
                    visible: !it.hidden,
                }
            })
            .collect()
    }

    /// Rebuilds all compact performance indices from the rich document.
    fn rebuild_perf_indices(&mut self) {
        let entries = self.perf_entries();
        self.runtime.rebuild(&entries);
        let tessellations: Vec<(u32, Arc<Vec<[f32; 2]>>)> = self
            .doc
            .items
            .iter()
            .filter(|item| !item.hidden && !item_is_open(item) && item.kind.is_open())
            .map(|item| (item.id, self.cached_points(item)))
            .collect();
        for (id, points) in tessellations {
            self.runtime.schedule_tessellation(id, points);
        }
    }

    // ----- history -----

    fn commit(&mut self, label: &str) {
        self.notice = None;
        if self.steps[self.cursor].doc == self.doc {
            return;
        }
        let before: Vec<perf_kit::ItemLite> = self.steps[self.cursor]
            .doc
            .items
            .iter()
            .map(|it| {
                let mut lite = perf_kit::ItemLite::new(it.id, it.x, it.y);
                lite.w = it.w;
                lite.h = it.h;
                lite.fill = it.fill;
                lite.parent = it.parent;
                lite
            })
            .collect();
        let after: Vec<perf_kit::ItemLite> = self
            .doc
            .items
            .iter()
            .map(|it| {
                let mut lite = perf_kit::ItemLite::new(it.id, it.x, it.y);
                lite.w = it.w;
                lite.h = it.h;
                lite.fill = it.fill;
                lite.parent = it.parent;
                lite
            })
            .collect();
        self.runtime.record_transition(&before, &after);
        self.steps.truncate(self.cursor + 1);
        self.steps.push(Step {
            label: label.to_string(),
            doc: self.doc.clone(),
        });
        self.cursor = self.steps.len() - 1;
        self.rebuild_perf_indices();
    }

    fn jump(&mut self, index: usize) {
        if index < self.steps.len() {
            self.cursor = index;
            self.doc = self.steps[index].doc.clone();
            self.rebuild_perf_indices();
            self.editing = None;
            self.drag = Drag::None;
            if let Some(id) = self.selected {
                if !self.doc.items.iter().any(|i| i.id == id) {
                    self.selected = None;
                }
            }
            self.notice = None;
        }
    }

    fn undo(&mut self) {
        if self.cursor > 0 {
            let _ = self.runtime.mirror_undo();
            self.jump(self.cursor - 1);
        }
    }

    fn redo(&mut self) {
        if self.cursor + 1 < self.steps.len() {
            let _ = self.runtime.mirror_redo();
            self.jump(self.cursor + 1);
        }
    }

    // ----- items -----

    fn add_item(&mut self, mut it: Item) -> u32 {
        it.id = self.next_id;
        self.next_id += 1;
        let id = it.id;
        self.doc.items.push(it);
        self.selected = Some(id);
        self.selected_set.clear();
        self.selected_set.push(id);
        id
    }

    fn set_tool(&mut self, tool: Tool) {
        if self.canvas_dimension_editing.is_some() {
            self.commit_canvas_dimension_edit();
        }
        self.pending_edit = None;
        if self.editing.is_some() {
            self.finish_edit();
        }
        if self.tool == Tool::Pen && tool != Tool::Pen {
            self.pen_points.clear();
        }
        // Explicit tool changes always return to that tool's panel. The
        // inspector is reserved for an explicit double-click on an object.
        self.inspector_open = false;
        self.tool = tool;
        self.runtime.set_tool(perf_tool(tool));
        self.notice = None;
        if matches!(tool, Tool::Draw | Tool::Pen | Tool::Hand | Tool::Canvas) {
            self.selected = None;
            self.selected_set.clear();
        }
        if tool == Tool::Canvas {
            self.clear_canvas_selection();
        }
    }

    /// Selects a shape preset without inserting an object. The next canvas
    /// drag creates the chosen shape at exactly the bounds the user draws.
    fn choose_shape(&mut self, idx: usize) {
        self.shape_idx = idx;
        self.set_tool(Tool::Shapes);
        self.notice = Some(format!(
            "{} selected — drag on the canvas to draw it",
            SHAPES[idx].0.label()
        ));
    }

    fn add_text(&mut self, font: i32, bold: bool, text: &str, at: Option<P>) {
        let (pw, ph) = (self.doc.page_w, self.doc.page_h);
        let w = (pw * 0.6).min(pw - 40.);
        let (x, y) = match at {
            Some(p) => (p.0, p.1),
            None => ((pw - w) / 2., ph * 0.4),
        };
        let mut it = Item::new(Kind::Text, x, y, w, 0., self.color);
        it.text = text.to_string();
        it.font = font;
        it.bold = bold;
        fit_text(&mut it);
        let id = self.add_item(it);
        self.set_tool(Tool::Select);
        // The next render() opens the rich text editor for the new item
        // so typing starts immediately.
        self.pending_edit = Some(id);
    }

    fn duplicate(&mut self) {
        if let Some(it) = self.selected_item().cloned() {
            self.paste_item(it);
        }
    }

    fn paste_item(&mut self, mut it: Item) {
        it.x += 24.;
        it.y += 24.;
        it.locked = false;
        it.hidden = false;
        self.add_item(it);
        self.commit("Duplicate");
    }

    fn arrange(&mut self, to_front: Option<bool>, one_step: Option<bool>) {
        let Some(id) = self.selected else { return };
        let Some(i) = self.doc.items.iter().position(|it| it.id == id) else {
            return;
        };
        let last = self.doc.items.len() - 1;
        match (to_front, one_step) {
            (Some(true), _) => {
                let it = self.doc.items.remove(i);
                self.doc.items.push(it);
            }
            (Some(false), _) => {
                let it = self.doc.items.remove(i);
                self.doc.items.insert(0, it);
            }
            (None, Some(true)) if i < last => self.doc.items.swap(i, i + 1),
            (None, Some(false)) if i > 0 => self.doc.items.swap(i, i - 1),
            _ => {}
        }
        self.commit("Arrange");
    }

    fn align(&mut self, how: Align) {
        let (pw, ph) = (self.doc.page_w, self.doc.page_h);
        let Some(it) = self.selected_item().cloned() else {
            return;
        };
        let (x0, y0, x1, y1) = bounds_of(&world_points(&it));
        let (dx, dy) = match how {
            Align::Left => (-x0, 0.),
            Align::Center => (pw / 2. - (x0 + x1) / 2., 0.),
            Align::Right => (pw - x1, 0.),
            Align::Top => (0., -y0),
            Align::Middle => (0., ph / 2. - (y0 + y1) / 2.),
            Align::Bottom => (0., ph - y1),
        };
        if let Some(it) = self.item_mut(it.id) {
            it.x += dx;
            it.y += dy;
        }
        self.commit("Align");
    }

    fn toggle_lock(&mut self) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.locked = !it.locked;
            }
            self.commit("Lock");
        }
    }

    /// Legacy single-toggle version of `choose_gradient` (kept for the
    /// context menu / future callers).
    #[allow(dead_code)]
    fn toggle_gradient(&mut self) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.gradient = !it.gradient;
                if it.gradient_to == WHITE {
                    it.gradient_to = it.outline;
                }
            }
            self.commit("Gradient");
        }
    }

    /// Sets the selected item's gradient mode from the inspector's
    /// segmented control: `None` turns the gradient off, `Some(kind)`
    /// enables it in that style.
    fn choose_gradient(&mut self, kind: Option<GradKind>) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                match kind {
                    None => it.gradient = false,
                    Some(k) => {
                        it.gradient = true;
                        it.gradient_kind = k;
                        if it.gradient_to == WHITE {
                            it.gradient_to = it.outline;
                        }
                    }
                }
            }
            self.commit("Gradient");
        }
    }

    /// Toggles the "fade to transparent" end stop of the gradient — the
    /// aurora / glass-glow look.
    fn set_gradient_fade(&mut self, on: bool) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.gradient_fade = on;
            }
            self.commit("Gradient fade");
        }
    }

    /// Enables or disables the soft drop shadow on the selected item.
    /// No-op (and no history entry) when the state already matches.
    fn set_shadow(&mut self, on: bool) {
        if let Some(id) = self.selected {
            let changed = self.item_mut(id).map(|it| it.shadow != on).unwrap_or(false);
            if changed {
                if let Some(it) = self.item_mut(id) {
                    it.shadow = on;
                }
                self.commit("Shadow");
            }
        }
    }

    fn toggle_bold(&mut self, cx: &mut Context<Self>) {
        self.apply_text_flag(text_editor::StyleFlag::Bold, cx);
    }

    /// Toggles the `hidden` flag on the selected element (Godot "Toggle
    /// visibility" in the scene tree).
    fn toggle_hidden(&mut self) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.hidden = !it.hidden;
            }
            self.commit("Visibility");
        }
    }

    /// Toggles visibility for an arbitrary element by id (used by the
    /// object tree rows).
    fn toggle_hidden_id(&mut self, id: u32) {
        if let Some(it) = self.item_mut(id) {
            it.hidden = !it.hidden;
        }
        self.commit("Visibility");
    }

    /// Toggles lock for an arbitrary element by id (used by the object
    /// tree rows).
    #[allow(dead_code)]
    fn toggle_lock_id(&mut self, id: u32) {
        if let Some(it) = self.item_mut(id) {
            it.locked = !it.locked;
        }
        self.commit("Lock");
    }

    /// Selects an element by id (used by the object tree rows).
    /// Selection alone does not replace the active tool panel; the inspector
    /// is opened explicitly by double-clicking an object on the canvas.
    fn select_id(&mut self, id: u32) {
        self.selected = Some(id);
        self.selected_set.clear();
        self.selected_set.push(id);
    }

    /// Begins in-place rename of an element from the object tree.
    fn begin_rename(&mut self, id: u32) {
        let buf = self
            .doc
            .items
            .iter()
            .find(|i| i.id == id)
            .map(|it| it.display_name())
            .unwrap_or_default();
        self.rename = Some(Rename { id, buf });
    }

    fn commit_rename(&mut self) {
        if let Some(r) = self.rename.take() {
            let trimmed = r.buf.trim();
            if trimmed.is_empty() {
                if let Some(it) = self.item_mut(r.id) {
                    it.name = None;
                }
            } else if let Some(it) = self.item_mut(r.id) {
                it.name = Some(trimmed.to_string());
            }
            self.commit("Rename");
        }
    }

    fn cancel_rename(&mut self) {
        self.rename = None;
    }

    /// Moves an element one slot up or down in the z-order (used by the
    /// object tree's up/down buttons and the context menu).
    #[allow(dead_code)]
    fn move_object(&mut self, id: u32, up: bool) {
        let Some(i) = self.doc.items.iter().position(|it| it.id == id) else {
            return;
        };
        if up && i + 1 < self.doc.items.len() {
            self.doc.items.swap(i, i + 1);
            self.commit("Object up");
        } else if !up && i > 0 {
            self.doc.items.swap(i, i - 1);
            self.commit("Object down");
        }
    }

    /// Deletes every element in `selected_set` (or just the primary
    /// `selected` if the set is empty). Marquee + shift-click selections
    /// therefore vanish in one keystroke, just like in Canva.
    fn delete_selected(&mut self) {
        let ids: Vec<u32> = if !self.selected_set.is_empty() {
            self.selected_set.clone()
        } else if let Some(id) = self.selected {
            vec![id]
        } else {
            Vec::new()
        };
        if ids.is_empty() {
            return;
        }
        self.doc.items.retain(|i| !ids.contains(&i.id));
        self.editing = None;
        self.pending_edit = None;
        self.selected = None;
        self.selected_set.clear();
        self.commit("Delete");
    }

    /// Opens the right-click context menu anchored at `pos` (window
    /// pixels), targeting `id`. If `id` is `None` a slim canvas-level
    /// menu is shown instead.
    fn open_menu(&mut self, pos: Point<Pixels>, target: Option<u32>) {
        if let Some(id) = target {
            self.selected = Some(id);
            self.selected_set.clear();
            self.selected_set.push(id);
        }
        self.menu = Some(ContextMenu { pos, target });
    }

    #[allow(dead_code)]
    fn close_menu(&mut self) {
        self.menu = None;
    }

    // ----- hierarchy (Godot-style scene tree) -----

    /// Returns the ids of all items whose `parent` is `group_id`, in
    /// z-order (the order they appear in `doc.items`).
    fn children_of(&self, group_id: u32) -> Vec<u32> {
        self.doc
            .items
            .iter()
            .filter(|i| i.parent == Some(group_id))
            .map(|i| i.id)
            .collect()
    }

    /// True if this item has at least one child in the tree.
    fn has_children(&self, id: u32) -> bool {
        self.doc.items.iter().any(|i| i.parent == Some(id))
    }

    /// Toggles the expand/collapse state of a group node.
    fn toggle_expand(&mut self, id: u32) {
        if self.expanded.contains(&id) {
            self.expanded.remove(&id);
        } else {
            self.expanded.insert(id);
        }
    }

    /// Walks the performance arena depth-first and returns visible rows
    /// (skipping children of collapsed groups). Each entry is `(item_id,
    /// depth)` where depth 0 = root.
    fn visible_tree(&self) -> Vec<(u32, usize)> {
        let mut out = Vec::new();
        for id in self.runtime.arena_rows() {
            let Some(item) = self.doc.items.iter().find(|it| it.id == id) else {
                continue;
            };
            let mut depth = 0;
            let mut parent = item.parent;
            let mut visible = true;
            while let Some(parent_id) = parent {
                depth += 1;
                let Some(parent_item) = self.doc.items.iter().find(|it| it.id == parent_id) else {
                    break;
                };
                if parent_item.kind == Kind::Group && !self.expanded.contains(&parent_id) {
                    visible = false;
                    break;
                }
                parent = parent_item.parent;
            }
            if visible {
                out.push((id, depth));
            }
        }
        out
    }

    /// Groups the current selection: creates a new `Kind::Group` item,
    /// reparents every selected item to it, and selects the group.
    fn group_selected(&mut self) {
        let ids: Vec<u32> = if !self.selected_set.is_empty() {
            self.selected_set.clone()
        } else if let Some(id) = self.selected {
            vec![id]
        } else {
            return;
        };
        if ids.is_empty() {
            return;
        }
        // Compute the bounding box of all selected items.
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for id in &ids {
            if let Some(it) = self.doc.items.iter().find(|i| i.id == *id) {
                let pts = world_points(it);
                let (bx0, by0, bx1, by1) = bounds_of(&pts);
                x0 = x0.min(bx0);
                y0 = y0.min(by0);
                x1 = x1.max(bx1);
                y1 = y1.max(by1);
            }
        }
        if x0 == f32::MAX {
            return;
        }
        let mut group = Item::new(Kind::Group, x0, y0, (x1 - x0).max(1.), (y1 - y0).max(1.), 0);
        group.name = Some("Group".to_string());
        let group_id = self.add_item(group);
        // Reparent.
        for id in &ids {
            if let Some(it) = self.item_mut(*id) {
                it.parent = Some(group_id);
            }
        }
        self.expanded.insert(group_id);
        self.commit("Group");
    }

    /// Ungroups the current selection: moves all children of the selected
    /// group to the group's parent, then deletes the group.
    fn ungroup_selected(&mut self) {
        let group_id = match self.selected {
            Some(id) => id,
            None => return,
        };
        let is_group = self
            .doc
            .items
            .iter()
            .find(|i| i.id == group_id)
            .map(|i| i.kind == Kind::Group)
            .unwrap_or(false);
        if !is_group {
            return;
        }
        let parent = self
            .doc
            .items
            .iter()
            .find(|i| i.id == group_id)
            .and_then(|i| i.parent);
        let children: Vec<u32> = self.children_of(group_id);
        for cid in &children {
            if let Some(it) = self.item_mut(*cid) {
                it.parent = parent;
            }
        }
        self.doc.items.retain(|i| i.id != group_id);
        self.selected = children.last().copied();
        self.selected_set = children;
        self.commit("Ungroup");
    }

    /// Toggles an italic flag on the selected text element.
    fn toggle_italic(&mut self, cx: &mut Context<Self>) {
        self.apply_text_flag(text_editor::StyleFlag::Italic, cx);
    }

    /// Toggles an underline flag on the selected text element.
    fn toggle_underline(&mut self, cx: &mut Context<Self>) {
        self.apply_text_flag(text_editor::StyleFlag::Underline, cx);
    }

    /// Sets the text alignment of the selected text element.
    fn set_align(&mut self, align: TextAlign, cx: &mut Context<Self>) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.align = align;
            }
            self.commit("Align text");
        }
        self.sync_editor_style(cx);
    }

    // ----- images -----

    fn image_asset(&self, id: Option<u32>) -> Option<&ImageAsset> {
        id.and_then(|i| self.image_assets.iter().find(|a| a.id == i))
    }

    /// Opens a file dialog, decodes the image and places it on the page.
    fn import_image(&mut self, at: Option<P>) {
        let path = rfd::FileDialog::new()
            .add_filter(
                "Image",
                &[
                    "png", "jpg", "jpeg", "bmp", "webp", "gif", "ico", "tif", "tiff",
                ],
            )
            .set_title("Import image")
            .pick_file();
        let Some(path) = path else { return };
        self.import_image_path(&path, at);
    }

    /// Decodes an image from a filesystem path and places it on the page.
    fn import_image_path(&mut self, path: &std::path::Path, at: Option<P>) {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "image".to_string());
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.notice = Some(format!("Import failed: {e}"));
                return;
            }
        };
        let rgba = match decode_image_bytes(&bytes) {
            Ok(r) => r,
            Err(e) => {
                self.notice = Some(format!("Unsupported image: {e}"));
                return;
            }
        };
        let (w, h) = (rgba.width(), rgba.height());
        if w == 0 || h == 0 {
            self.notice = Some("The image file is empty".to_string());
            return;
        }
        let asset = ImageAsset {
            id: self.next_image_id,
            name: file_name.clone(),
            bytes,
            w,
            h,
            pixels: Some(rgba.clone()),
            texture: texture_from_pixels(&rgba),
        };
        self.next_image_id += 1;
        // Scale so the image fits comfortably on the page.
        let max_w = self.doc.page_w * 0.5;
        let max_h = self.doc.page_h * 0.5;
        let scale = (max_w / w as f32).min(max_h / h as f32).min(1.0);
        let (dw, dh) = (w as f32 * scale, h as f32 * scale);
        let (x, y) = match at {
            Some(p) => (
                p.0.clamp(0., (self.doc.page_w - dw).max(0.)),
                p.1.clamp(0., (self.doc.page_h - dh).max(0.)),
            ),
            None => ((self.doc.page_w - dw) / 2., (self.doc.page_h - dh) / 2.),
        };
        let mut it = Item::new(Kind::Image, x, y, dw, dh, WHITE);
        it.image_id = Some(asset.id);
        it.name = Some(file_name.clone());
        self.image_assets.push(asset);
        self.add_item(it);
        self.set_tool(Tool::Select);
        self.commit("Import image");
        self.notice = Some(format!("Imported {file_name}"));
    }

    /// Applies a one-click destructive edit to the selected image's asset.
    /// The original file bytes are kept so "Reset image" can restore them.
    /// (Image edits are intentionally outside document undo.)
    fn apply_image_op(&mut self, op: ImageOp) {
        let Some(id) = self.selected else { return };
        let (asset_id, crop, fill, grad_to, has_gradient) =
            match self.doc.items.iter().find(|i| i.id == id) {
                Some(it) if it.kind == Kind::Image => (
                    it.image_id,
                    it.image_crop,
                    it.fill,
                    it.gradient_to,
                    it.gradient,
                ),
                _ => return,
            };
        let Some(asset_id) = asset_id else { return };
        let Some(idx) = self.image_assets.iter().position(|a| a.id == asset_id) else {
            return;
        };
        let Some(pixels) = self.image_assets[idx].pixels.clone() else {
            return;
        };
        let swap_sides = matches!(op, ImageOp::Rotate90 | ImageOp::Rotate270);
        let result: RgbaImage;
        if op == ImageOp::ApplyCrop {
            let (cl, ct, cr, cb) = crop;
            let vw = (1. - cl - cr).clamp(0.01, 1.);
            let vh = (1. - ct - cb).clamp(0.01, 1.);
            let (w, h) = (pixels.width(), pixels.height());
            let x0 = ((cl * w as f32).floor() as u32).min(w.saturating_sub(1));
            let y0 = ((ct * h as f32).floor() as u32).min(h.saturating_sub(1));
            let cw = ((vw * w as f32).ceil() as u32).clamp(1, w - x0);
            let ch = ((vh * h as f32).ceil() as u32).clamp(1, h - y0);
            let cropped = image::imageops::crop_imm(&pixels, x0, y0, cw, ch).to_image();
            // Keep the on-page width; the height follows the new aspect.
            if let Some(it) = self.item_mut(id) {
                let new_w = it.w;
                it.h = new_w * ch as f32 / cw.max(1) as f32;
                it.image_crop = (0., 0., 0., 0.);
            }
            result = cropped;
        } else {
            let dynimg = DynamicImage::ImageRgba8(pixels);
            let out = match op {
                ImageOp::Rotate90 => dynimg.rotate90(),
                ImageOp::Rotate270 => dynimg.rotate270(),
                ImageOp::FlipH => dynimg.fliph(),
                ImageOp::FlipV => dynimg.flipv(),
                ImageOp::Grayscale => dynimg.grayscale(),
                ImageOp::Invert => {
                    let mut d = dynimg;
                    d.invert();
                    d
                }
                ImageOp::Sepia => DynamicImage::ImageRgba8(sepia_filter(dynimg.to_rgba8())),
                ImageOp::Duotone => {
                    // Shadow tone from Fill, highlight tone from the
                    // gradient end (or white when no gradient is set).
                    let c8 = |c: u32| [(c >> 16) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8];
                    let light = if has_gradient { grad_to } else { WHITE };
                    DynamicImage::ImageRgba8(duotone_filter(dynimg.to_rgba8(), c8(fill), c8(light)))
                }
                ImageOp::Grain => DynamicImage::ImageRgba8(grain_filter(dynimg.to_rgba8(), 18)),
                ImageOp::Brighten => dynimg.brighten(12),
                ImageOp::Darken => dynimg.brighten(-12),
                ImageOp::ContrastUp => dynimg.adjust_contrast(12.),
                ImageOp::ContrastDown => dynimg.adjust_contrast(-12.),
                ImageOp::HueShift => dynimg.huerotate(20),
                ImageOp::Reset => {
                    let bytes = self.image_assets[idx].bytes.clone();
                    match decode_image_bytes(&bytes) {
                        Ok(r) => DynamicImage::ImageRgba8(r),
                        Err(e) => {
                            self.notice = Some(format!("Reset failed: {e}"));
                            return;
                        }
                    }
                }
                ImageOp::ApplyCrop => unreachable!(),
            };
            result = out.to_rgba8();
        }
        let asset = &mut self.image_assets[idx];
        asset.w = result.width();
        asset.h = result.height();
        asset.texture = texture_from_pixels(&result);
        asset.pixels = Some(result);
        if swap_sides {
            if let Some(it) = self.item_mut(id) {
                std::mem::swap(&mut it.w, &mut it.h);
            }
        }
        self.commit("Image size");
        self.notice = Some(match op {
            ImageOp::Reset => "Image reset to the original file".to_string(),
            ImageOp::ApplyCrop => "Crop applied to the pixels".to_string(),
            _ => "Image updated — Reset image undoes all edits".to_string(),
        });
    }

    fn clear_image_crop(&mut self) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.image_crop = (0., 0., 0., 0.);
            }
            self.commit("Clear crop");
        }
    }

    // ----- rich text styling -----

    /// Toggles a formatting flag. While a text item is being edited the
    /// flag applies to the active selection (rich, per-range styling, like
    /// Canva); otherwise it flips the whole element's base flag.
    fn apply_text_flag(&mut self, flag: text_editor::StyleFlag, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        let is_text = self
            .doc
            .items
            .iter()
            .any(|i| i.id == id && i.kind == Kind::Text);
        if !is_text {
            return;
        }
        if self.editing == Some(id) {
            if let Some(ed) = self.text_editor.clone() {
                self.refocus_editor = true;
                ed.update(cx, |te, cx| te.toggle_style_in_selection(flag, cx));
                self.sync_item_from_editor(id, cx);
                self.commit("Text style");
                return;
            }
        }
        if let Some(it) = self.item_mut(id) {
            match flag {
                text_editor::StyleFlag::Bold => it.bold = !it.bold,
                text_editor::StyleFlag::Italic => it.italic = !it.italic,
                text_editor::StyleFlag::Underline => it.underline = !it.underline,
                text_editor::StyleFlag::Strikethrough => it.strikethrough = !it.strikethrough,
            }
        }
        self.commit("Text style");
        self.sync_editor_style(cx);
    }

    /// Clears rich-text overrides: inside the editing selection when a
    /// range is selected (or the whole buffer otherwise), and the whole
    /// element when not editing.
    fn clear_text_format(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        let is_text = self
            .doc
            .items
            .iter()
            .any(|i| i.id == id && i.kind == Kind::Text);
        if !is_text {
            return;
        }
        if self.editing == Some(id) {
            if let Some(ed) = self.text_editor.clone() {
                self.refocus_editor = true;
                ed.update(cx, |te, cx| te.clear_style_in_selection(cx));
                self.sync_item_from_editor(id, cx);
                self.commit("Clear formatting");
                return;
            }
        }
        if let Some(it) = self.item_mut(id) {
            it.bold = false;
            it.italic = false;
            it.underline = false;
            it.strikethrough = false;
            it.text_spans.clear();
        }
        self.commit("Clear formatting");
        self.sync_editor_style(cx);
    }

    /// Toolbar state: is the flag active for the current selection (or the
    /// whole item when not editing)?
    fn text_flag_state(&self, flag: text_editor::StyleFlag, cx: &Context<Self>) -> bool {
        if let Some(ed) = &self.text_editor {
            if self.editing.is_some() {
                return ed.read(cx).flag_active(flag);
            }
        }
        self.selected_item()
            .map(|it| match flag {
                text_editor::StyleFlag::Bold => it.bold,
                text_editor::StyleFlag::Italic => it.italic,
                text_editor::StyleFlag::Underline => it.underline,
                text_editor::StyleFlag::Strikethrough => it.strikethrough,
            })
            .unwrap_or(false)
    }

    /// Pulls the text and rich-text spans out of the embedded editor into
    /// the document item so the canvas, object tree, exports and undo
    /// history all stay in sync.
    fn sync_item_from_editor(&mut self, id: u32, cx: &Context<Self>) {
        let Some(ed) = self.text_editor.clone() else {
            return;
        };
        let (text, spans) = {
            let e = ed.read(cx);
            (e.text().to_string(), e.spans().to_vec())
        };
        if let Some(it) = self.item_mut(id) {
            it.text = text;
            it.text_spans = Self::spans_to_item(&spans, it);
            fit_text(it);
        }
    }

    /// Item spans → editor spans (clamped to the text).
    fn item_to_editor_spans(it: &Item) -> Vec<text_editor::Span> {
        let len = it.text.len();
        it.text_spans
            .iter()
            .filter_map(|s| {
                let (a, b) = (s.start.min(len), s.end.min(len));
                (a < b).then(|| text_editor::Span {
                    start: a,
                    end: b,
                    flags: text_editor::StyleFlags {
                        bold: s.bold,
                        italic: s.italic,
                        underline: s.underline,
                        strikethrough: s.strikethrough,
                        color: s.color,
                    },
                })
            })
            .collect()
    }

    /// Editor spans → item spans (normalised against the item's base flags).
    fn spans_to_item(spans: &[text_editor::Span], it: &Item) -> Vec<TextSpan> {
        let len = it.text.len();
        let base = text_editor::StyleFlags {
            bold: it.bold,
            italic: it.italic,
            underline: it.underline,
            strikethrough: it.strikethrough,
            color: None,
        };
        let mut out: Vec<TextSpan> = Vec::new();
        for s in spans {
            let (a, b) = (s.start.min(len), s.end.min(len));
            if a >= b || s.flags == base {
                continue;
            }
            let t = TextSpan {
                start: a,
                end: b,
                bold: s.flags.bold,
                italic: s.flags.italic,
                underline: s.flags.underline,
                strikethrough: s.flags.strikethrough,
                color: s.flags.color,
            };
            if let Some(last) = out.last_mut() {
                if last.end == t.start
                    && last.bold == t.bold
                    && last.italic == t.italic
                    && last.underline == t.underline
                    && last.strikethrough == t.strikethrough
                    && last.color == t.color
                {
                    last.end = t.end;
                    continue;
                }
            }
            out.push(t);
        }
        out
    }

    // ----- export -----

    /// The ids to include in a selection export: the current selection with
    /// groups expanded into their children.
    fn selection_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = if !self.selected_set.is_empty() {
            self.selected_set.clone()
        } else {
            self.selected.map(|id| vec![id]).unwrap_or_default()
        };
        for _ in 0..100 {
            let groups: Vec<u32> = ids
                .iter()
                .copied()
                .filter(|id| {
                    self.doc
                        .items
                        .iter()
                        .any(|i| i.id == *id && i.kind == Kind::Group)
                })
                .collect();
            if groups.is_empty() {
                break;
            }
            for gid in groups {
                ids.retain(|x| *x != gid);
                for c in self.doc.items.iter().filter(|c| c.parent == Some(gid)) {
                    if !ids.contains(&c.id) {
                        ids.push(c.id);
                    }
                }
            }
        }
        ids
    }

    /// Exports with the inspector's Export scope (objects / region).
    fn do_export(&mut self, fmt: ExportFormat) {
        let scope = if self.export_scope_objects {
            ExportScope::Selection
        } else {
            ExportScope::Region
        };
        self.do_export_scoped(fmt, scope);
    }

    /// Builds the SVG for the scope, asks for a file name (defaulting to
    /// the project name) and writes the file. PNG and JPG render at 2×.
    fn do_export_scoped(&mut self, fmt: ExportFormat, scope: ExportScope) {
        // Warm the worker-side compact export path while the authoritative
        // rich SVG is built synchronously for the current export request.
        self.runtime.request_export_preview();
        // A project name being typed should become the default file name.
        if self.name_editing {
            self.commit_project_name();
        }
        let (svg, vw, vh): (String, f32, f32) = match scope {
            ExportScope::Page => (
                export_svg(&self.doc, &self.image_assets),
                self.doc.page_w,
                self.doc.page_h,
            ),
            ExportScope::Selection => {
                let ids = self.selection_ids();
                if ids.is_empty() {
                    self.notice = Some("Select an object to export first".to_string());
                    return;
                }
                match export_selection_svg(&self.doc, &self.image_assets, &ids) {
                    Some(v) => v,
                    None => {
                        self.notice = Some("Nothing to export".to_string());
                        return;
                    }
                }
            }
            ExportScope::Region => {
                let Some(((x0, y0), (x1, y1))) = self.export_region else {
                    self.notice = Some("Draw an export region first".to_string());
                    return;
                };
                let (w, h) = ((x1 - x0).max(1.), (y1 - y0).max(1.));
                (
                    export_region_svg(&self.doc, &self.image_assets, (x0, y0, x1, y1)),
                    w,
                    h,
                )
            }
        };
        let base = sanitize_file_name(&self.project_name);
        let default = match scope {
            ExportScope::Page => base,
            ExportScope::Selection => format!("{base} - object"),
            ExportScope::Region => format!("{base} - crop"),
        };
        let ext = fmt.ext();
        let path = rfd::FileDialog::new()
            .add_filter(fmt.label(), &[ext])
            .set_title("Export image")
            .set_file_name(format!("{default}.{ext}"))
            .save_file();
        let Some(mut path) = path else {
            self.notice = Some("Export canceled".to_string());
            return;
        };
        if path.extension().is_none() {
            path.set_extension(ext);
        }
        let bytes = match fmt {
            ExportFormat::Svg => svg.into_bytes(),
            ExportFormat::Png => {
                match rasterize_rgba(&svg, vw, vh, 2.0).and_then(|p| png_bytes(&p)) {
                    Ok(b) => b,
                    Err(e) => {
                        self.notice = Some(format!("Export failed: {e}"));
                        return;
                    }
                }
            }
            ExportFormat::Jpg => {
                match rasterize_rgba(&svg, vw, vh, 2.0).and_then(|p| jpeg_bytes(&p)) {
                    Ok(b) => b,
                    Err(e) => {
                        self.notice = Some(format!("Export failed: {e}"));
                        return;
                    }
                }
            }
        };
        let shown = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        self.notice = Some(match fs::write(&path, bytes) {
            Ok(()) => format!("Exported {shown}"),
            Err(e) => format!("Export failed: {e}"),
        });
    }

    fn set_region_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        let (pw, ph) = (self.doc.page_w, self.doc.page_h);
        let x0 = x0.clamp(0., (pw - 1.).max(0.));
        let y0 = y0.clamp(0., (ph - 1.).max(0.));
        let x1 = x1.clamp(x0 + 1., pw);
        let y1 = y1.clamp(y0 + 1., ph);
        self.export_region = Some(((x0, y0), (x1, y1)));
    }

    fn region_from_selection(&mut self) {
        let Some((x0, y0, x1, y1)) = self.selection_bounds() else {
            self.notice = Some("Select an object first".to_string());
            return;
        };
        self.set_region_rect(x0, y0, x1, y1);
        self.notice = Some("Region set to the selection's bounds".to_string());
    }

    fn selection_bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let ids = self.selection_ids();
        if ids.is_empty() {
            return None;
        }
        let mut bounds: Option<(f32, f32, f32, f32)> = None;
        for it in self.doc.items.iter() {
            if !ids.contains(&it.id) || it.hidden || it.kind == Kind::Group {
                continue;
            }
            let (x0, y0, x1, y1) = bounds_of(&world_points(it));
            bounds = Some(match bounds {
                None => (x0, y0, x1, y1),
                Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
            });
        }
        bounds
    }

    // ----- project save / open -----

    /// Serialises the whole editor state (items, images, view) to the
    /// `.studio` XML format. Reopening the file restores everything.
    fn serialize_project(&self) -> String {
        let mut used: Vec<u32> = self.doc.items.iter().filter_map(|i| i.image_id).collect();
        used.sort_unstable();
        used.dedup();
        let expanded: Vec<String> = self.expanded.iter().map(|id| id.to_string()).collect();
        let mut xml = String::from("<?xml version='1.0' encoding='UTF-8'?>\n");
        xml.push_str(&format!(
            "<studio version='1' name='{}' pageW='{:.2}' pageH='{:.2}' bg='#{:06x}' zoom='{:.4}' panX='{:.2}' panY='{:.2}' grid='{}' autoCanvas='{}' tool='{}' expanded='{}' selected='{}' nextId='{}' nextImageId='{}' leftPanelW='{:.1}' rightPanelW='{:.1}'>",
            escape_xml(&self.project_name),
            self.doc.page_w,
            self.doc.page_h,
            self.doc.bg,
            self.zoom,
            self.pan.0,
            self.pan.1,
            b01(self.show_grid),
            b01(self.auto_canvas),
            tool_name(self.tool),
            expanded.join(","),
            self.selected.map(|id| id.to_string()).unwrap_or_default(),
            self.next_id,
            self.next_image_id,
            self.left_w,
            self.right_w,
        ));
        if !used.is_empty() {
            xml.push_str("<assets>");
            for a in &self.image_assets {
                if !used.contains(&a.id) {
                    continue;
                }
                if let Some(pixels) = &a.pixels {
                    if let Ok(png) = png_bytes(pixels) {
                        xml.push_str(&format!(
                            "<asset id='{}' name='{}' w='{}' h='{}'>{}</asset>",
                            a.id,
                            escape_xml(&a.name),
                            a.w,
                            a.h,
                            b64_encode(&png),
                        ));
                    }
                }
            }
            xml.push_str("</assets>");
        }
        xml.push_str("<items>");
        for it in &self.doc.items {
            xml.push_str(&item_to_xml(it));
        }
        xml.push_str("</items></studio>");
        xml
    }

    fn save_project(&mut self) {
        if self.name_editing {
            self.commit_project_name();
        }
        let xml = self.serialize_project();
        let file = format!("{}.studio", sanitize_file_name(&self.project_name));
        let path = match self.tab_path.clone() {
            Some(path) => Some(path),
            None => rfd::FileDialog::new()
                .add_filter("Studio design", &["studio"])
                .set_title("Save project")
                .set_file_name(file)
                .save_file(),
        };
        let Some(mut path) = path else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("studio");
        }
        let shown = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match fs::write(&path, xml) {
            Ok(()) => {
                self.tab_path = Some(path);
                self.sync_active_tab();
                self.notice = Some(format!("Saved {shown}"));
            }
            Err(e) => self.notice = Some(format!("Save failed: {e}")),
        }
    }

    fn open_project(&mut self) {
        let paths = rfd::FileDialog::new()
            .add_filter("Studio design", &["studio"])
            .set_title("Open project")
            .pick_files();
        let Some(paths) = paths else { return };
        if paths.is_empty() {
            return;
        }

        self.sync_active_tab();
        let original = self.capture_tab();
        let original_index = self.active_tab;
        let mut opened = Vec::new();
        let mut failures = Vec::new();

        for path in paths {
            match fs::read_to_string(&path) {
                Ok(xml) => match self.load_project_xml(&xml) {
                    Ok(()) => {
                        self.tab_path = Some(path);
                        opened.push(self.capture_tab());
                    }
                    Err(e) => failures.push(e),
                },
                Err(e) => failures.push(e.to_string()),
            }
        }

        self.active_tab = original_index;
        self.apply_tab(original);
        let opened_count = opened.len();
        self.tabs.extend(opened);
        if opened_count > 0 {
            self.active_tab = self.tabs.len() - 1;
            let target = self.tabs[self.active_tab].clone();
            self.apply_tab(target);
            self.notice = Some(format!(
                "Opened {opened_count} document{}",
                if opened_count == 1 { "" } else { "s" }
            ));
        }
        if !failures.is_empty() {
            self.notice = Some(format!(
                "{} document{} failed to open",
                failures.len(),
                if failures.len() == 1 { "" } else { "s" }
            ));
        }
    }

    fn load_project_xml(&mut self, xml: &str) -> Result<(), String> {
        let root = parse_xml(xml).ok_or_else(|| "Corrupted project file".to_string())?;
        if root.name != "studio" {
            return Err("Not a Studio project file".to_string());
        }
        let mut doc = Doc {
            items: Vec::new(),
            page_w: root.attr_f("pageW", 1080.),
            page_h: root.attr_f("pageH", 1080.),
            bg: root.attr_hex("bg", WHITE),
        };
        let mut assets: Vec<ImageAsset> = Vec::new();
        if let Some(assets_node) = root.child("assets") {
            for a in assets_node.children("asset") {
                let bytes = b64_decode(&a.text)
                    .ok_or_else(|| "Corrupted image data in project".to_string())?;
                let rgba = decode_image_bytes(&bytes)?;
                let (w, h) = (rgba.width(), rgba.height());
                assets.push(ImageAsset {
                    id: a.attr_u("id", 0),
                    name: a.attr("name").unwrap_or("image").to_string(),
                    bytes,
                    w,
                    h,
                    pixels: Some(rgba.clone()),
                    texture: texture_from_pixels(&rgba),
                });
            }
        }
        if let Some(items_node) = root.child("items") {
            for n in items_node.children("item") {
                doc.items.push(item_from_xml(n)?);
            }
        }
        let selected = root
            .attr("selected")
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|id| doc.items.iter().any(|i| i.id == *id));
        let zoom = root.attr_f("zoom", 0.5).clamp(0.05, 8.);
        let pan = (root.attr_f("panX", 0.), root.attr_f("panY", 0.));
        let show_grid = root.attr_b("grid");
        let auto_canvas = root
            .attr("autoCanvas")
            .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
            .unwrap_or(true);
        let tool = root
            .attr("tool")
            .and_then(tool_from_name)
            .unwrap_or(Tool::Select);
        let expanded: HashSet<u32> = root
            .attr("expanded")
            .unwrap_or("")
            .split(',')
            .filter_map(|v| v.parse::<u32>().ok())
            .collect();
        let next_id = root.attr_u("nextId", 1).max(
            doc.items
                .iter()
                .map(|i| i.id)
                .max()
                .map(|m| m + 1)
                .unwrap_or(1),
        );
        let next_image_id = root.attr_u("nextImageId", 1).max(
            assets
                .iter()
                .map(|a| a.id)
                .max()
                .map(|m| m + 1)
                .unwrap_or(1),
        );

        self.doc = doc;
        self.image_assets = assets;
        self.steps = vec![Step {
            label: "Open project".to_string(),
            doc: self.doc.clone(),
        }];
        self.cursor = 0;
        self.next_id = next_id;
        self.next_image_id = next_image_id;
        self.project_name = root.attr("name").unwrap_or("Untitled design").to_string();
        self.zoom = zoom;
        self.fit = false;
        self.vp_seen = (-1., -1.);
        self.pan = pan;
        self.show_grid = show_grid;
        self.auto_canvas = auto_canvas;
        self.tool = tool;
        self.runtime.set_tool(perf_tool(tool));
        self.expanded = expanded;
        self.selected = selected;
        self.selected_set = selected.map(|id| vec![id]).unwrap_or_default();
        self.editing = None;
        self.text_editor = None;
        self.pending_edit = None;
        self.refocus_editor = false;
        self.inspector_open = false;
        self.export_region = None;
        self.export_region_active = false;
        self.left_w = root.attr_f("leftPanelW", 290.).clamp(200., 460.);
        self.right_w = root.attr_f("rightPanelW", 340.).clamp(260., 560.);
        self.rebuild_perf_indices();
        Ok(())
    }

    // ----- project name -----

    fn begin_name_edit(&mut self) {
        if self.name_editing {
            return;
        }
        self.name_editing = true;
        self.name_buf = self.project_name.clone();
        self.filtering = false;
        self.font_dropdown_open = false;
        self.rename = None;
    }

    fn commit_project_name(&mut self) {
        self.name_editing = false;
        let t = self.name_buf.trim();
        self.project_name = if t.is_empty() {
            "Untitled design".to_string()
        } else {
            t.to_string()
        };
    }

    // ----- gpui-flowtext rich-text editor -----

    /// Ensures the four `ColorPickerState` entities exist. Called from
    /// `render()` because `ColorPickerState::new` requires a `Window`,
    /// which isn't available in `Editor::new`.
    fn ensure_color_states(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fill_color_state.is_none() {
            let state = cx.new(|cx| ColorPickerState::new(window, cx));
            // Subscribe to Change events — this only fires when the
            // user actually picks a new colour, not on every state
            // update. The closure converts the Hsla to a u32 hex and
            // calls apply_color.
            cx.subscribe(&state, Self::on_fill_color_change).detach();
            self.fill_color_state = Some(state);
        }
        if self.outline_color_state.is_none() {
            let state = cx.new(|cx| ColorPickerState::new(window, cx));
            cx.subscribe(&state, Self::on_outline_color_change).detach();
            self.outline_color_state = Some(state);
        }
        if self.bg_color_state.is_none() {
            let state = cx.new(|cx| ColorPickerState::new(window, cx));
            cx.subscribe(&state, Self::on_bg_color_change).detach();
            self.bg_color_state = Some(state);
        }
        if self.text_color_state.is_none() {
            let state = cx.new(|cx| ColorPickerState::new(window, cx));
            cx.subscribe(&state, Self::on_text_color_change).detach();
            self.text_color_state = Some(state);
        }
        if self.shadow_color_state.is_none() {
            let state = cx.new(|cx| ColorPickerState::new(window, cx));
            cx.subscribe(&state, Self::on_shadow_color_change).detach();
            self.shadow_color_state = Some(state);
        }
    }

    /// Converts an `Hsla` to a `u32` RGB hex value (ignoring alpha).
    fn hsla_to_hex(hsla: Hsla) -> u32 {
        let rgba: Rgba = hsla.into();
        ((rgba.r.clamp(0., 1.) * 255.).round() as u32) << 16
            | ((rgba.g.clamp(0., 1.) * 255.).round() as u32) << 8
            | (rgba.b.clamp(0., 1.) * 255.).round() as u32
    }

    fn on_fill_color_change(
        &mut self,
        _state: Entity<ColorPickerState>,
        event: &ColorPickerEvent,
        cx: &mut Context<Self>,
    ) {
        if let ColorPickerEvent::Change(Some(c)) = event {
            self.apply_color(Swatch::Fill, Self::hsla_to_hex(*c), cx);
            cx.notify();
        }
    }

    fn on_outline_color_change(
        &mut self,
        _state: Entity<ColorPickerState>,
        event: &ColorPickerEvent,
        cx: &mut Context<Self>,
    ) {
        if let ColorPickerEvent::Change(Some(c)) = event {
            self.apply_color(Swatch::Outline, Self::hsla_to_hex(*c), cx);
            cx.notify();
        }
    }

    fn on_bg_color_change(
        &mut self,
        _state: Entity<ColorPickerState>,
        event: &ColorPickerEvent,
        cx: &mut Context<Self>,
    ) {
        if let ColorPickerEvent::Change(Some(c)) = event {
            self.apply_color(Swatch::Background, Self::hsla_to_hex(*c), cx);
            cx.notify();
        }
    }

    fn on_text_color_change(
        &mut self,
        _state: Entity<ColorPickerState>,
        event: &ColorPickerEvent,
        cx: &mut Context<Self>,
    ) {
        if let ColorPickerEvent::Change(Some(c)) = event {
            self.apply_color(Swatch::Fill, Self::hsla_to_hex(*c), cx);
            cx.notify();
        }
    }

    fn on_shadow_color_change(
        &mut self,
        _state: Entity<ColorPickerState>,
        event: &ColorPickerEvent,
        cx: &mut Context<Self>,
    ) {
        if let ColorPickerEvent::Change(Some(c)) = event {
            self.apply_color(Swatch::Shadow, Self::hsla_to_hex(*c), cx);
            cx.notify();
        }
    }

    /// Loads the system font family list once and caches it in
    /// `self.font_cache`. Subsequent calls are no-ops. This fixes the
    /// lag the user reported: the font dropdown was re-enumerating OS
    /// fonts on every render. Now we fetch the list once at startup
    /// and the dropdown just filters the cached `Vec<String>`.
    fn load_fonts_if_needed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.font_cache.is_empty() {
            return;
        }
        // Query the same font database used by GPUI's text renderer. This
        // keeps the dropdown and the canvas in sync with the native Linux,
        // macOS, or Windows installation instead of showing fake names.
        let mut fonts: Vec<String> = cx
            .text_system()
            .all_font_names()
            .into_iter()
            .filter(|name| {
                !name.trim().is_empty() && !name.starts_with('.') && !name.starts_with('#')
            })
            .collect();
        fonts.sort_by_key(|name| name.to_lowercase());
        fonts.dedup();
        if fonts.is_empty() {
            if let Some(probed) = self.runtime.probed_fonts() {
                fonts.extend(probed.iter().cloned());
            } else {
                self.runtime.request_font_probe();
                fonts.push(".SystemUIFont".to_string());
            }
        }
        fonts.sort_by_key(|name| name.to_lowercase());
        fonts.dedup();
        self.font_cache = fonts;
    }

    fn apply_color(&mut self, target: Swatch, hex: u32, cx: &mut Context<Self>) {
        match target {
            Swatch::Fill => {
                self.color = hex;
                let Some(id) = self.selected else { return };
                // While a text item is being edited the colour applies to
                // the active selection (rich per-range colour).
                if self.editing == Some(id)
                    && self.text_editor.is_some()
                    && self
                        .doc
                        .items
                        .iter()
                        .any(|i| i.id == id && i.kind == Kind::Text)
                {
                    let applied = self
                        .text_editor
                        .as_ref()
                        .map(|ed| ed.update(cx, |te, cx| te.set_color_in_selection(hex, cx)))
                        .unwrap_or(false);
                    if applied {
                        self.refocus_editor = true;
                        self.sync_item_from_editor(id, cx);
                        self.commit("Text colour");
                        return;
                    }
                }
                if let Some(it) = self.item_mut(id) {
                    it.fill = hex;
                }
                self.commit("Colour");
            }
            Swatch::Outline => {
                if let Some(id) = self.selected {
                    if let Some(it) = self.item_mut(id) {
                        it.outline = hex;
                        if it.gradient {
                            it.gradient_to = hex;
                        }
                        if it.line_w == 0 {
                            it.line_w = 6;
                        }
                    }
                    self.commit("Outline");
                }
            }
            Swatch::Background => {
                self.doc.bg = hex;
                self.commit("Background");
            }
            Swatch::Shadow => {
                if let Some(id) = self.selected {
                    if let Some(it) = self.item_mut(id) {
                        it.shadow_color = hex;
                    }
                    self.commit("Shadow colour");
                }
            }
        }
    }

    fn set_look(&mut self, look: Look) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.tune.look = look;
            }
            self.commit("Look");
        }
    }

    fn reset_tune(&mut self) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                it.tune = Tune::NEUTRAL;
            }
            self.commit("Reset tune");
        }
    }

    fn canvas_dimension_value(&self, dimension: CanvasDimension) -> f32 {
        match dimension {
            CanvasDimension::Width => self.doc.page_w,
            CanvasDimension::Height => self.doc.page_h,
        }
    }

    fn begin_canvas_dimension_edit(&mut self, dimension: CanvasDimension) {
        if self.canvas_dimension_editing != Some(dimension) {
            if self.canvas_dimension_editing.is_some() {
                self.commit_canvas_dimension_edit();
            }
            self.canvas_dimension_editing = Some(dimension);
            self.canvas_dimension_start = self.canvas_dimension_value(dimension);
            self.canvas_dimension_buf = format!("{}", self.canvas_dimension_start.round() as i32);
            self.canvas_dimension_replace = true;
        }
    }

    fn update_canvas_dimension(&mut self, dimension: CanvasDimension, value: f32) {
        let value = value.clamp(64., 20_000.);
        match dimension {
            CanvasDimension::Width => self.doc.page_w = value,
            CanvasDimension::Height => self.doc.page_h = value,
        }
        self.fit = false;
        self.vp_seen = (-1., -1.);
    }

    fn commit_canvas_dimension_edit(&mut self) {
        let Some(dimension) = self.canvas_dimension_editing.take() else {
            return;
        };
        if let Ok(value) = self.canvas_dimension_buf.parse::<f32>() {
            self.update_canvas_dimension(dimension, value);
        } else {
            self.update_canvas_dimension(dimension, self.canvas_dimension_start);
        }
        self.canvas_dimension_buf.clear();
        self.canvas_dimension_replace = false;
        if self.canvas_dimension_value(dimension) != self.canvas_dimension_start {
            self.commit("Resize canvas");
        }
    }

    fn cancel_canvas_dimension_edit(&mut self) {
        if let Some(dimension) = self.canvas_dimension_editing.take() {
            self.update_canvas_dimension(dimension, self.canvas_dimension_start);
        }
        self.canvas_dimension_buf.clear();
        self.canvas_dimension_replace = false;
    }

    fn set_page(&mut self, w: f32, h: f32) {
        self.doc.page_w = w.max(64.);
        self.doc.page_h = h.max(64.);
        self.fit = true;
        self.vp_seen = (-1., -1.);
        self.commit("Resize canvas");
    }

    fn extend_canvas(&mut self, dw: f32, dh: f32) {
        self.doc.page_w = (self.doc.page_w + dw).max(64.);
        self.doc.page_h = (self.doc.page_h + dh).max(64.);
        self.fit = true;
        self.vp_seen = (-1., -1.);
        self.commit("Extend canvas");
    }

    fn auto_expand_canvas(&mut self) {
        if !self.auto_canvas {
            return;
        }
        let mut max_x = self.doc.page_w;
        let mut max_y = self.doc.page_h;
        for it in &self.doc.items {
            if it.hidden || it.kind == Kind::Group {
                continue;
            }
            let points = world_points(it);
            if points.is_empty() {
                continue;
            }
            let (_, _, x1, y1) = bounds_of(&points);
            max_x = max_x.max(x1 + 80.);
            max_y = max_y.max(y1 + 80.);
        }
        if max_x > self.doc.page_w || max_y > self.doc.page_h {
            self.doc.page_w = max_x;
            self.doc.page_h = max_y;
            self.fit = true;
            self.vp_seen = (-1., -1.);
        }
    }

    fn zoom_by(&mut self, factor: f32) {
        self.fit = false;
        self.zoom = (self.zoom * factor).clamp(0.05, 8.);
    }

    fn zoom_fit(&mut self) {
        self.fit = true;
        self.pan = (0., 0.);
        // Force one fit pass even when the viewport dimensions have not
        // changed since the previous render.
        self.vp_seen = (-1., -1.);
    }

    fn toggle_grid(&mut self) {
        self.show_grid = !self.show_grid;
    }

    // ----- sliders -----

    fn param_value(&self, p: Param) -> i32 {
        // Export-region params read from editor state, not the selection.
        if let Some(((x0, y0), (x1, y1))) = self.export_region {
            match p {
                Param::RegionX => return x0.round() as i32,
                Param::RegionY => return y0.round() as i32,
                Param::RegionW => return (x1 - x0).round() as i32,
                Param::RegionH => return (y1 - y0).round() as i32,
                _ => {}
            }
        }
        match self.selected_item() {
            Some(it) => match p {
                Param::Brightness => it.tune.b,
                Param::Hue => it.tune.h,
                Param::Saturation => it.tune.s,
                Param::Opacity => it.opacity,
                Param::Radius => it.radius,
                Param::FontSize => it.font,
                Param::Width => it.line_w,
                Param::LineHeight => (it.line_height * 100.).round() as i32,
                Param::LetterSpacing => (it.letter_spacing * 100.).round() as i32,
                Param::ImageCropL => (it.image_crop.0 * 100.).round() as i32,
                Param::ImageCropT => (it.image_crop.1 * 100.).round() as i32,
                Param::ImageCropR => (it.image_crop.2 * 100.).round() as i32,
                Param::ImageCropB => (it.image_crop.3 * 100.).round() as i32,
                Param::GradientAngle => it.gradient_angle,
                Param::ShadowBlur => it.shadow_blur,
                Param::ShadowOffX => it.shadow_dx,
                Param::ShadowOffY => it.shadow_dy,
                Param::RegionX | Param::RegionY | Param::RegionW | Param::RegionH => 0,
            },
            None => match p {
                Param::Opacity => 100,
                Param::FontSize => 48,
                Param::Width => self.brush,
                Param::LineHeight => 130,
                Param::LetterSpacing => 0,
                _ => 0,
            },
        }
    }

    fn set_param(&mut self, p: Param, v: i32) {
        if p == Param::Width {
            self.brush = v.max(1);
        }
        if let Some(((ox0, oy0), (ox1, oy1))) = self.export_region {
            match p {
                Param::RegionX => {
                    let w = ox1 - ox0;
                    self.set_region_rect(v as f32, oy0, v as f32 + w, oy1);
                    return;
                }
                Param::RegionY => {
                    let h = oy1 - oy0;
                    self.set_region_rect(ox0, v as f32, ox1, v as f32 + h);
                    return;
                }
                Param::RegionW => {
                    self.set_region_rect(ox0, oy0, ox0 + v as f32, oy1);
                    return;
                }
                Param::RegionH => {
                    self.set_region_rect(ox0, oy0, ox1, oy0 + v as f32);
                    return;
                }
                _ => {}
            }
        }
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                match p {
                    Param::Brightness => it.tune.b = v,
                    Param::Hue => it.tune.h = v,
                    Param::Saturation => it.tune.s = v,
                    Param::Opacity => it.opacity = v,
                    Param::Radius => it.radius = v,
                    Param::FontSize => {
                        it.font = v;
                        fit_text(it);
                    }
                    Param::Width => it.line_w = v,
                    Param::LineHeight => {
                        it.line_height = (v as f32 / 100.).clamp(0.5, 4.);
                        fit_text(it);
                    }
                    Param::LetterSpacing => {
                        it.letter_spacing = v as f32 / 100.;
                    }
                    Param::ImageCropL => {
                        it.image_crop.0 = (v as f32 / 100.).clamp(0., 0.98);
                        it.image_crop.2 = it.image_crop.2.min(0.98 - it.image_crop.0);
                    }
                    Param::ImageCropT => {
                        it.image_crop.1 = (v as f32 / 100.).clamp(0., 0.98);
                        it.image_crop.3 = it.image_crop.3.min(0.98 - it.image_crop.1);
                    }
                    Param::ImageCropR => {
                        it.image_crop.2 = (v as f32 / 100.).clamp(0., 0.98);
                        it.image_crop.0 = it.image_crop.0.min(0.98 - it.image_crop.2);
                    }
                    Param::ImageCropB => {
                        it.image_crop.3 = (v as f32 / 100.).clamp(0., 0.98);
                        it.image_crop.1 = it.image_crop.1.min(0.98 - it.image_crop.3);
                    }
                    Param::GradientAngle => it.gradient_angle = v.rem_euclid(360),
                    Param::ShadowBlur => it.shadow_blur = v,
                    Param::ShadowOffX => it.shadow_dx = v,
                    Param::ShadowOffY => it.shadow_dy = v,
                    Param::RegionX | Param::RegionY | Param::RegionW | Param::RegionH => {}
                }
            }
        }
        // Typography params (font size, line height, letter spacing) that
        // affect the live TextEditor mark it dirty; the next render()
        // pushes the new style into the editor via sync_editor_style.
        if matches!(
            p,
            Param::FontSize | Param::LineHeight | Param::LetterSpacing
        ) && self.editing.is_some()
        {
            self.editor_style_dirty = true;
        }
    }

    fn set_from_x(&mut self, p: Param, x: Pixels) {
        let b = self.tracks[p.index()].get();
        let w = f32::from(b.size.width);
        if w <= 1. {
            return;
        }
        let t = (f32::from(x - b.origin.x) / w).clamp(0., 1.);
        let (lo, hi) = p.range();
        self.set_param(p, lo + (t * (hi - lo) as f32).round() as i32);
    }

    // ----- text editing -----

    fn start_edit(&mut self, id: u32, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = Some(id);
        self.selected = Some(id);
        self.text_selection = None;
        self.text_selecting = false;
        self.text_selection_anchor = self.caret;
        self.replace_on_type = replace;
        self.caret = if replace {
            0
        } else {
            self.item_mut(id)
                .map(|it| it.text.chars().count())
                .unwrap_or(0)
        };

        // Create the embedded Zed-style TextEditor. It takes over all text
        // interaction: caret, mouse selection (with real glyph hit-testing),
        // word/line/paragraph selection via double- and triple-click,
        // keyboard movement with word granularity, clipboard, undo/redo,
        // IME composition — and rich per-range styling.
        if let Some(it) = self.doc.items.iter().find(|i| i.id == id).cloned() {
            if it.kind == Kind::Text {
                let z = self.zoom;
                let mut style = text_editor::TextStyleSpec::new(
                    it.font_family.clone(),
                    px(it.font as f32 * z),
                    item_color(&it, it.fill),
                );
                style.bold = it.bold;
                style.italic = it.italic;
                style.underline = it.underline;
                style.strikethrough = it.strikethrough;
                style.line_height = it.line_height;
                style.align = match it.align {
                    TextAlign::Left => text_editor::TextAlign::Left,
                    TextAlign::Center => text_editor::TextAlign::Center,
                    TextAlign::Right => text_editor::TextAlign::Right,
                };
                let text = if replace { "" } else { it.text.as_str() }.to_string();
                let spans = Self::item_to_editor_spans(&it);
                let editor = cx.new(|cx| {
                    let mut te = text_editor::TextEditor::new(text, style, window, cx);
                    te.multiline = true;
                    te
                });
                cx.subscribe(&editor, |this, ed, event: &text_editor::TextEvent, cx| {
                    this.on_text_editor_event(ed, event, cx);
                })
                .detach();
                // Restore the item's rich-text spans and focus immediately
                // so typing works without clicking the text first.
                editor.update(cx, |te, cx| {
                    te.set_spans(spans, cx);
                    te.focus(window, cx);
                });
                self.text_editor = Some(editor);
            }
        }
    }

    /// Handles events from the embedded TextEditor: `Changed` syncs the
    /// text back into the document item so SVG export, the object label
    /// and undo history stay current; `Blur`/`Cancel` finish editing.
    fn on_text_editor_event(
        &mut self,
        ed: Entity<text_editor::TextEditor>,
        event: &text_editor::TextEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            text_editor::TextEvent::Changed => {
                if let Some(id) = self.editing {
                    let text = ed.read(cx).text().to_string();
                    let spans = ed.read(cx).spans().to_vec();
                    if let Some(it) = self.item_mut(id) {
                        it.text = text;
                        it.text_spans = Self::spans_to_item(&spans, it);
                        fit_text(it);
                    }
                    cx.notify();
                }
            }
            text_editor::TextEvent::Cancel | text_editor::TextEvent::Submit => {
                self.finish_edit();
                cx.notify();
            }
            // Blur keeps the editing session alive: inspector buttons and
            // the colour picker legitimately take focus while text is being
            // edited (and refocus via `refocus_editor`). Canvas clicks,
            // tool switches and Escape finish the edit through their own
            // paths.
            text_editor::TextEvent::Blur => {}
        }
    }

    /// Pushes the item's current formatting (family, size, weight, style,
    /// underline, colour, alignment, line height) into the embedded
    /// TextEditor so inspector changes are visible immediately while
    /// editing. Font size is in screen pixels (item size × zoom).
    fn sync_editor_style(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.editing else { return };
        let Some(it) = self.doc.items.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        let Some(editor) = self.text_editor.clone() else {
            return;
        };
        let z = self.zoom;
        editor.update(cx, |te, cx| {
            let mut style = text_editor::TextStyleSpec::new(
                it.font_family.clone(),
                px(it.font as f32 * z),
                item_color(&it, it.fill),
            );
            style.bold = it.bold;
            style.italic = it.italic;
            style.underline = it.underline;
            style.strikethrough = it.strikethrough;
            style.line_height = it.line_height;
            style.align = match it.align {
                TextAlign::Left => text_editor::TextAlign::Left,
                TextAlign::Center => text_editor::TextAlign::Center,
                TextAlign::Right => text_editor::TextAlign::Right,
            };
            te.set_style(style, cx);
        });
    }

    fn finish_edit(&mut self) {
        if let Some(id) = self.editing.take() {
            // Remove the embedded TextEditor. Its content has already been
            // synced on every TextEvent::Changed, so the item text is
            // current.
            self.text_editor = None;
            self.text_selection = None;
            self.text_selecting = false;
            let empty = self
                .item_mut(id)
                .map(|it| it.text.trim().is_empty())
                .unwrap_or(false);
            if empty {
                self.doc.items.retain(|i| i.id != id);
                self.selected = None;
            }
            self.replace_on_type = false;
            self.caret = 0;
            self.commit("Edit text");
        }
    }

    /// Inserts `input` at the caret position, then advances the caret past
    /// the inserted text. If `replace_on_type` is set the existing text is
    /// wiped first (the "type to replace placeholder" behaviour Canva uses
    /// for newly-added text boxes).
    fn delete_text_selection(&mut self, id: u32) -> bool {
        let Some((start, end)) = self.text_selection.take() else {
            return false;
        };
        if start == end {
            return false;
        }
        if let Some(item) = self.item_mut(id) {
            let start_byte = item
                .text
                .char_indices()
                .nth(start)
                .map(|(i, _)| i)
                .unwrap_or_else(|| item.text.len());
            let end_byte = item
                .text
                .char_indices()
                .nth(end)
                .map(|(i, _)| i)
                .unwrap_or_else(|| item.text.len());
            item.text.replace_range(start_byte..end_byte, "");
            fit_text(item);
        }
        self.caret = start;
        self.text_selection_anchor = start;
        true
    }

    fn type_into(&mut self, id: u32, input: &str) {
        let replace = self.replace_on_type;
        let mut caret = self.caret;
        let sel = self.text_selection;
        if let Some(it) = self.item_mut(id) {
            let chars: Vec<char> = it.text.chars().collect();
            let (start, end) = sel.unwrap_or((caret, caret));
            let start = start.min(chars.len());
            let end = end.min(chars.len()).max(start);
            let start_byte = it
                .text
                .char_indices()
                .nth(start)
                .map(|(i, _)| i)
                .unwrap_or_else(|| it.text.len());
            let end_byte = it
                .text
                .char_indices()
                .nth(end)
                .map(|(i, _)| i)
                .unwrap_or_else(|| it.text.len());
            if replace {
                it.text.clear();
                caret = 0;
            } else {
                it.text.replace_range(start_byte..end_byte, input);
                caret = start + input.chars().count();
            }
            fit_text(it);
        }
        self.caret = caret;
        self.text_selection = None;
        self.text_selection_anchor = caret;
        self.replace_on_type = false;
    }

    /// Approximate "click to position caret": figures out which line the
    /// click landed on, then which character within that line, and sets
    /// the caret accordingly. The line height and per-glyph width match
    /// the rough metrics used by `fit_text`.
    fn caret_at(&self, id: u32, p: P) -> Option<usize> {
        let it = self.doc.items.iter().find(|i| i.id == id)?;
        if it.kind != Kind::Text {
            return None;
        }
        let lx = (p.0 - it.x).max(0.);
        let ly = (p.1 - it.y).max(0.);
        let f = it.font as f32;
        let line_h = f * 1.3;
        let lines: Vec<&str> = it.text.split('\n').collect();
        let line_idx = ((ly / line_h).floor() as usize).min(lines.len().saturating_sub(1));
        let char_w = (f * 0.52).max(1.);
        let line = lines.get(line_idx).copied().unwrap_or("");
        let char_idx_in_line = ((lx / char_w).round() as usize).min(line.chars().count());
        let mut caret = 0usize;
        for (i, l) in lines.iter().enumerate() {
            if i == line_idx {
                break;
            }
            caret += l.chars().count() + 1; // +1 for '\n'
        }
        caret += char_idx_in_line;
        Some(caret)
    }

    #[allow(dead_code)] // kept for the planned click-to-position caret mode
    fn move_caret_to(&mut self, id: u32, p: P) {
        if let Some(caret) = self.caret_at(id, p) {
            self.caret = caret;
        }
    }

    fn key_down(&mut self, ev: &KeyDownEvent) {
        let key = ev.keystroke.key.as_str();
        self.runtime.input_key(
            ev.keystroke
                .key_char
                .as_deref()
                .and_then(|s| s.chars().next())
                .unwrap_or('\0'),
        );
        let m = ev.keystroke.modifiers;
        let cmd = m.control || m.platform;

        // Rename mode takes priority over everything else: keystrokes
        // go to the rename buffer until Enter (commit) or Escape (cancel).
        // We check `is_some()` first and only borrow the buffer mutably
        // inside each arm, so `self.cancel_rename()` / `self.commit_rename()`
        // can still take `&mut self` without conflicting with the buffer
        // borrow.
        if self.rename.is_some() {
            match key {
                "escape" => {
                    self.cancel_rename();
                    return;
                }
                "enter" => {
                    self.commit_rename();
                    return;
                }
                "backspace" => {
                    if let Some(r) = self.rename.as_mut() {
                        r.buf.pop();
                    }
                    return;
                }
                "space" => {
                    if let Some(r) = self.rename.as_mut() {
                        r.buf.push(' ');
                    }
                    return;
                }
                _ => {
                    if let Some(ch) = ev.keystroke.key_char.clone() {
                        if !cmd {
                            if let Some(r) = self.rename.as_mut() {
                                r.buf.push_str(&ch);
                            }
                        }
                    }
                    return;
                }
            }
        }

        // Canvas dimension mode accepts digits and updates the page live.
        if let Some(dimension) = self.canvas_dimension_editing {
            match key {
                "escape" => self.cancel_canvas_dimension_edit(),
                "enter" => self.commit_canvas_dimension_edit(),
                "backspace" => {
                    self.canvas_dimension_replace = false;
                    self.canvas_dimension_buf.pop();
                    if let Ok(value) = self.canvas_dimension_buf.parse::<f32>() {
                        self.update_canvas_dimension(dimension, value);
                    }
                }
                _ if !cmd => {
                    if let Some(ch) = ev.keystroke.key_char.as_deref() {
                        if ch.chars().all(|c| c.is_ascii_digit()) {
                            if self.canvas_dimension_replace {
                                self.canvas_dimension_buf.clear();
                                self.canvas_dimension_replace = false;
                            }
                            self.canvas_dimension_buf.push_str(ch);
                            if let Ok(value) = self.canvas_dimension_buf.parse::<f32>() {
                                self.update_canvas_dimension(dimension, value);
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        // Filter mode: typing goes to the object_filter buffer.
        if self.filtering {
            match key {
                "escape" => {
                    self.filtering = false;
                    self.object_filter.clear();
                    return;
                }
                "enter" => {
                    self.filtering = false;
                    return;
                }
                "backspace" => {
                    self.object_filter.pop();
                    return;
                }
                "space" => {
                    self.object_filter.push(' ');
                    return;
                }
                _ => {
                    if let Some(ch) = ev.keystroke.key_char.clone() {
                        if !cmd {
                            self.object_filter.push_str(&ch);
                        }
                    }
                    return;
                }
            }
        }

        // Font filter mode: when the font dropdown is open, typing
        // filters the font list. This is separate from the object filter
        // so both can coexist.
        if self.font_dropdown_open {
            match key {
                "escape" => {
                    self.font_dropdown_open = false;
                    self.font_filter.clear();
                    return;
                }
                "enter" => {
                    self.font_dropdown_open = false;
                    self.font_filter.clear();
                    return;
                }
                "backspace" => {
                    self.font_filter.pop();
                    return;
                }
                "space" => {
                    self.font_filter.push(' ');
                    return;
                }
                _ => {
                    if let Some(ch) = ev.keystroke.key_char.clone() {
                        if !cmd {
                            self.font_filter.push_str(&ch);
                        }
                    }
                    return;
                }
            }
        }

        // Project-name editing: keystrokes go to the name buffer until
        // Enter (commit) or Escape (cancel).
        if self.name_editing {
            match key {
                "escape" => {
                    self.name_editing = false;
                }
                "enter" => self.commit_project_name(),
                "backspace" => {
                    self.name_buf.pop();
                }
                "space" => {
                    self.name_buf.push(' ');
                }
                _ => {
                    if let Some(ch) = ev.keystroke.key_char.clone() {
                        if !cmd {
                            self.name_buf.push_str(&ch);
                        }
                    }
                }
            }
            return;
        }

        // The embedded TextEditor owns all keyboard input while it is
        // focused: movement, selection, clipboard, undo/redo and IME all
        // arrive through its own key bindings and EntityInputHandler.
        // Everything here would be double-processed, so return early.
        if self.text_editor.is_some() {
            return;
        }

        if let Some(id) = self.editing {
            match key {
                "escape" => self.finish_edit(),
                "backspace" => {
                    if self.delete_text_selection(id) {
                        return;
                    }
                    let replace = self.replace_on_type;
                    let mut caret = self.caret;
                    if let Some(it) = self.item_mut(id) {
                        if replace {
                            it.text.clear();
                            caret = 0;
                        } else if caret > 0 {
                            let prev_byte = it
                                .text
                                .char_indices()
                                .nth(caret - 1)
                                .map(|(i, _)| i)
                                .unwrap_or(0);
                            let next_byte = it
                                .text
                                .char_indices()
                                .nth(caret)
                                .map(|(i, _)| i)
                                .unwrap_or_else(|| it.text.len());
                            it.text.replace_range(prev_byte..next_byte, "");
                            caret -= 1;
                        }
                        fit_text(it);
                    }
                    self.caret = caret;
                    self.replace_on_type = false;
                }
                "delete" => {
                    if self.delete_text_selection(id) {
                        return;
                    }
                    let caret = self.caret;
                    if let Some(it) = self.item_mut(id) {
                        let total = it.text.chars().count();
                        if caret < total {
                            let cur_byte = it
                                .text
                                .char_indices()
                                .nth(caret)
                                .map(|(i, _)| i)
                                .unwrap_or_else(|| it.text.len());
                            let next_byte = it
                                .text
                                .char_indices()
                                .nth(caret + 1)
                                .map(|(i, _)| i)
                                .unwrap_or_else(|| it.text.len());
                            it.text.replace_range(cur_byte..next_byte, "");
                            fit_text(it);
                        }
                    }
                }
                "enter" => self.type_into(id, "\n"),
                "space" => self.type_into(id, " "),
                "left" => {
                    if self.caret > 0 {
                        self.caret -= 1;
                    }
                }
                "right" => {
                    let total = self
                        .doc
                        .items
                        .iter()
                        .find(|i| i.id == id)
                        .map(|it| it.text.chars().count())
                        .unwrap_or(0);
                    if self.caret < total {
                        self.caret += 1;
                    }
                }
                "home" => {
                    if let Some(it) = self.doc.items.iter().find(|i| i.id == id) {
                        let mut caret = self.caret;
                        while caret > 0 {
                            let prev = it
                                .text
                                .char_indices()
                                .nth(caret - 1)
                                .map(|(_, c)| c)
                                .unwrap_or('\0');
                            if prev == '\n' {
                                break;
                            }
                            caret -= 1;
                        }
                        self.caret = caret;
                    }
                }
                "end" => {
                    if let Some(it) = self.doc.items.iter().find(|i| i.id == id) {
                        let total = it.text.chars().count();
                        let mut caret = self.caret;
                        while caret < total {
                            let cur = it
                                .text
                                .char_indices()
                                .nth(caret)
                                .map(|(_, c)| c)
                                .unwrap_or('\0');
                            if cur == '\n' {
                                break;
                            }
                            caret += 1;
                        }
                        self.caret = caret;
                    }
                }
                _ => {
                    if !cmd {
                        if let Some(ch) = ev.keystroke.key_char.clone() {
                            self.type_into(id, &ch);
                        }
                    }
                }
            }
            return;
        }

        if cmd {
            match key {
                "z" => {
                    if m.shift {
                        self.redo()
                    } else {
                        self.undo()
                    }
                }
                "y" => self.redo(),
                "d" => self.duplicate(),
                "c" => self.clipboard = self.selected_item().cloned(),
                "v" => {
                    if let Some(it) = self.clipboard.clone() {
                        self.paste_item(it);
                    }
                }
                "a" => {
                    // Select all.
                    self.selected_set = self.doc.items.iter().map(|i| i.id).collect();
                    self.selected = self.selected_set.last().copied();
                }
                "g" => {
                    // Ctrl+G groups the selection; Ctrl+Shift+G ungroups.
                    if m.shift {
                        self.ungroup_selected();
                    } else {
                        self.group_selected();
                    }
                }
                // Ctrl+S saves the project; Ctrl+O opens one.
                "s" => self.save_project(),
                "o" => self.open_project(),
                _ => {}
            }
            return;
        }

        let step = if m.shift { 10. } else { 1. };
        match key {
            "delete" | "backspace" => self.delete_selected(),
            "enter" if self.tool == Tool::Pen => self.finish_pen(false),
            "escape" => {
                if self.tool == Tool::Pen {
                    self.pen_points.clear();
                    self.draft.clear();
                }
                self.selected = None;
                self.selected_set.clear();
                self.menu = None;
                self.inspector_open = false;
                self.export_menu_open = false;
                self.export_region_active = false;
                self.name_editing = false;
            }
            "f2" => {
                // Godot-style: F2 renames the selected node.
                if let Some(id) = self.selected {
                    self.begin_rename(id);
                }
            }
            "left" => self.nudge(-step, 0.),
            "right" => self.nudge(step, 0.),
            "up" => self.nudge(0., -step),
            "down" => self.nudge(0., step),
            "v" => self.set_tool(Tool::Select),
            "r" => self.set_tool(Tool::Shapes),
            "t" => self.set_tool(Tool::Text),
            "p" => self.set_tool(Tool::Draw),
            "b" => self.set_tool(Tool::Pen),
            "h" => self.set_tool(Tool::Hand),
            "c" => self.set_tool(Tool::Canvas),
            "=" | "+" => self.zoom_by(1.2),
            "-" => self.zoom_by(1. / 1.2),
            "0" => self.zoom_fit(),
            _ => {}
        }
    }

    fn nudge(&mut self, dx: f32, dy: f32) {
        if let Some(id) = self.selected {
            if let Some(it) = self.item_mut(id) {
                if !it.locked {
                    it.x += dx;
                    it.y += dy;
                }
            }
            self.commit("Nudge");
        }
    }

    // ----- pointer -----

    fn hit_handle(&self, it: &Item, pos: Point<Pixels>) -> Option<Handle> {
        // Mouse events are in window coordinates while handle_points() is in
        // page coordinates. Use the exact same conversion as object picking;
        // mixing the two spaces caused handle clicks to miss and fall through
        // to Shapes::begin_create(), which created a new rectangle.
        let p = self.to_page(pos);
        let tolerance = 12. / self.zoom.max(0.05);
        for (handle, point) in handle_points(it, self.zoom) {
            if ((p.0 - point.0).powi(2) + (p.1 - point.1).powi(2)).sqrt() <= tolerance {
                return Some(handle);
            }
        }
        None
    }

    fn pick(&self, p: P) -> Option<u32> {
        let tol = 4. / self.zoom;
        let candidates = self.runtime.query_point([p.0, p.1]);
        let candidate_ids: HashSet<u32> = candidates.into_iter().collect();
        self.doc
            .items
            .iter()
            .rev()
            .filter(|i| {
                !i.hidden
                    && i.kind != Kind::Group
                    && (candidate_ids.is_empty() || candidate_ids.contains(&i.id))
            })
            .find(|i| {
                let points = self.cached_points(i);
                hit_item_with_points(i, p, tol, &points)
            })
            .map(|i| i.id)
    }

    /// "Pick underneath" — Canva/Figma behaviour when the user holds Alt (or
    /// clicks again on the same spot) and wants the element below the
    /// currently selected one. We walk the z-stack from front to back,
    /// skipping everything at-or-above the current selection, and return
    /// the first hit.
    fn pick_below(&self, p: P, current: Option<u32>) -> Option<u32> {
        let tol = 4. / self.zoom;
        let mut skipping = current.is_some();
        for it in self.doc.items.iter().rev().filter(|i| !i.hidden) {
            if let Some(id) = current {
                if it.id == id {
                    skipping = false;
                    continue;
                }
            }
            if skipping {
                continue;
            }
            if hit_item(it, p, tol) {
                return Some(it.id);
            }
        }
        // Nothing below — wrap around to the topmost hit again.
        if current.is_some() {
            return self.pick(p);
        }
        None
    }

    fn pen_near_start(&self, p: P) -> bool {
        let Some(first) = self.pen_points.first() else {
            return false;
        };
        let radius = 14. / self.zoom.max(0.05);
        (first.point.0 - p.0).powi(2) + (first.point.1 - p.1).powi(2) <= radius * radius
    }

    fn pen_hit_handle(&self, p: P) -> Option<(usize, PenHandle)> {
        let radius = 12. / self.zoom.max(0.05);
        for (index, node) in self.pen_points.iter().enumerate().rev() {
            let candidates = [
                (PenHandle::Out, node.out_handle),
                (PenHandle::In, node.in_handle),
            ];
            for (handle, point) in candidates {
                if ((point.0 - p.0).powi(2) + (point.1 - p.1).powi(2)).sqrt() <= radius {
                    return Some((index, handle));
                }
            }
        }
        None
    }

    fn pointer_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.to_page(ev.position);
        self.pointer_page = Some(p);
        self.runtime
            .input_down(f32::from(ev.position.x), f32::from(ev.position.y));
        if self.tool == Tool::Hand {
            self.runtime.push_temporary_hand();
        }

        // Any click commits an in-progress project-name edit and closes
        // the export dropdown.
        if self.name_editing {
            self.commit_project_name();
        }
        if self.export_menu_open {
            self.export_menu_open = false;
        }

        // If a context-menu item was just clicked, its `on_mouse_down`
        // handler already performed the action and set this flag. We
        // reset it and return so the canvas doesn't also start a drag
        // at the same position.
        if self.menu_actioned {
            self.menu_actioned = false;
            return;
        }

        // If the context menu is open and the user clicked outside it
        // (the click reached this function, so it wasn't on a menu item),
        // dismiss the menu and return. The next click will interact with
        // the canvas normally.
        if self.menu.is_some() {
            self.menu = None;
            return;
        }

        // When the embedded Zed-style TextEditor is active it owns all
        // interaction with the text. A click that lands outside the text
        // item finishes the edit (the editor also blurs and emits Blur,
        // which finishes too — belt and braces); a click inside the text
        // is handled by the TextEditor's own mouse handlers.
        if self.text_editor.is_some() {
            let on_same = self.pick(p) == self.editing;
            if !on_same {
                self.finish_edit();
            }
            return;
        }

        if self.editing.is_some() {
            let on_same = self.pick(p) == self.editing;
            if !on_same {
                self.finish_edit();
            } else {
                // Click inside the text being edited -> move or extend
                // the real text selection. Dragging continues extending it.
                if let Some(id) = self.editing {
                    if let Some(caret) = self.caret_at(id, p) {
                        if ev.click_count >= 2 {
                            if let Some(item) = self.doc.items.iter().find(|item| item.id == id) {
                                let chars: Vec<char> = item.text.chars().collect();
                                let mut start = caret.min(chars.len());
                                let mut end = start;
                                while start > 0 && !chars[start - 1].is_whitespace() {
                                    start -= 1;
                                }
                                while end < chars.len() && !chars[end].is_whitespace() {
                                    end += 1;
                                }
                                self.text_selection = Some((start, end));
                                self.caret = end;
                            }
                        } else {
                            if !ev.modifiers.shift {
                                self.text_selection_anchor = caret;
                            }
                            self.caret = caret;
                            let a = self.text_selection_anchor;
                            self.text_selection =
                                (a != caret).then_some((a.min(caret), a.max(caret)));
                            self.text_selecting = true;
                        }
                    }
                }
                return;
            }
        }

        match self.tool {
            Tool::Canvas => {}
            Tool::Hand => self.drag = Drag::Pan { last: ev.position },
            Tool::Draw => {
                // Drawing should not reset the current selection or the
                // active tool panel. Selection can still be cleared with
                // Escape or by explicitly changing tools.
                self.draft = vec![p];
                self.drag = Drag::Draw;
            }
            Tool::Pen => {
                // Each click creates a visible anchor. Dragging immediately
                // after the click pulls a symmetric Bézier tangent, exactly
                // like the basic Illustrator pen gesture.
                if self.pen_points.len() >= 2 && self.pen_near_start(p) {
                    // The first anchor is a close-path target. A single click
                    // now commits a filled shape instead of dragging the
                    // anchor handle or adding another point.
                    self.finish_pen(true);
                } else if let Some((index, handle)) = self.pen_hit_handle(p) {
                    // Handles are painted in the overlay, so hit-test them
                    // before the anchor-creation path. This prevents a click
                    // on a handle from accidentally adding a new point.
                    self.drag = Drag::Pen {
                        index,
                        handle: Some(handle),
                    };
                } else if ev.click_count >= 2 && self.pen_points.len() >= 2 {
                    self.finish_pen(false);
                } else {
                    self.pen_points.push(PenPoint {
                        point: p,
                        in_handle: p,
                        out_handle: p,
                    });
                    self.drag = Drag::Pen {
                        index: self.pen_points.len() - 1,
                        handle: None,
                    };
                }
            }
            Tool::Shapes => {
                // The palette remains active, but clicking an existing object
                // should still select and manipulate it instead of creating
                // another object on top of it.
                if self.pick(p).is_some() {
                    self.select_or_move(ev, p, window, cx);
                } else {
                    self.begin_create(p);
                }
            }
            Tool::Text => match self.pick(p) {
                Some(id)
                    if self
                        .doc
                        .items
                        .iter()
                        .any(|i| i.id == id && i.kind == Kind::Text) =>
                {
                    self.start_edit(id, false, window, cx)
                }
                _ => self.add_text(48, true, "Add a heading", Some(p)),
            },
            Tool::Select | Tool::Tune => self.select_or_move(ev, p, window, cx),
        }
    }

    fn select_or_move(
        &mut self,
        ev: &MouseDownEvent,
        p: P,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Alt-click anywhere on the canvas cycles the selection to the
        // element underneath the current one (Canva/Figma "pick behind").
        let m = &ev.modifiers;
        if m.alt {
            if let Some(id) = self.pick_below(p, self.selected) {
                self.selected = Some(id);
                self.selected_set.clear();
                self.selected_set.push(id);
            }
            return;
        }

        if matches!(self.tool, Tool::Select | Tool::Shapes) {
            if let Some(it) = self.selected_item().cloned() {
                if !it.locked {
                    if let Some(h) = self.hit_handle(&it, ev.position) {
                        self.drag = match h {
                            Handle::Rotate => Drag::Rotate { id: it.id },
                            Handle::Size(sx, sy) => Drag::Resize {
                                id: it.id,
                                handle: (sx, sy),
                                start: it,
                            },
                        };
                        return;
                    }
                }
            }
        }
        match self.pick(p) {
            Some(id) => {
                // Shift-click toggles membership in the multi-selection set.
                if m.shift {
                    if let Some(pos) = self.selected_set.iter().position(|x| *x == id) {
                        self.selected_set.remove(pos);
                        self.selected = self.selected_set.last().copied();
                    } else {
                        self.selected_set.push(id);
                        self.selected = Some(id);
                    }
                    return;
                }
                self.selected = Some(id);
                self.selected_set.clear();
                self.selected_set.push(id);
                let Some(it) = self.doc.items.iter().find(|i| i.id == id).cloned() else {
                    return;
                };
                if ev.click_count >= 2 && self.tool == Tool::Select {
                    // Double-click opens the inspector for this object
                    // and, for text, enters editing mode.
                    self.inspector_open = true;
                    if it.kind == Kind::Text {
                        self.start_edit(id, false, window, cx);
                    }
                } else if !it.locked && matches!(self.tool, Tool::Select | Tool::Shapes) {
                    // Single click selects but does NOT open the
                    // inspector — the tool panel stays visible.
                    self.drag = Drag::Move {
                        id,
                        last: p,
                        raw: (it.x, it.y),
                    };
                }
            }
            None => {
                // Do not reset selection or inspector/tool-panel state just
                // because the canvas background was clicked. Escape is the
                // explicit deselect action. In Select mode we still start a
                // marquee so the user can replace the selection by dragging.
                if self.tool == Tool::Select {
                    self.drag = Drag::Marquee {
                        start: p,
                        current: p,
                    };
                }
            }
        }
    }

    fn begin_create(&mut self, p: P) {
        let (kind, radius) = SHAPES[self.shape_idx];
        let mut it = Item::new(kind, p.0, p.1, 1., 1., self.color);
        it.radius = radius;
        if kind == Kind::Line {
            it.pts = vec![(0., 0.), (1., 1.)];
            it.line_w = self.brush.max(4);
        }
        let id = self.add_item(it);
        self.drag = Drag::Create { id, start: p };
    }

    fn snap_move(&mut self, id: u32, raw: P) -> P {
        let (pw, ph) = (self.doc.page_w, self.doc.page_h);
        let thr = 6. / self.zoom;
        let Some(me) = self.doc.items.iter().find(|i| i.id == id).cloned() else {
            return raw;
        };
        let mut xs = vec![0., pw / 2., pw];
        let mut ys = vec![0., ph / 2., ph];
        for o in self.doc.items.iter().filter(|o| o.id != id) {
            xs.extend([o.x, o.x + o.w / 2., o.x + o.w]);
            ys.extend([o.y, o.y + o.h / 2., o.y + o.h]);
        }
        let mine_x = [raw.0, raw.0 + me.w / 2., raw.0 + me.w];
        let mine_y = [raw.1, raw.1 + me.h / 2., raw.1 + me.h];
        let best = |mine: &[f32; 3], targets: &[f32]| -> Option<(f32, f32)> {
            let mut best: Option<(f32, f32)> = None;
            for m in mine {
                for t in targets {
                    let d = t - m;
                    if d.abs() < thr && best.map_or(true, |(bd, _)| d.abs() < bd.abs()) {
                        best = Some((d, *t));
                    }
                }
            }
            best
        };
        self.guides.clear();
        let mut out = raw;
        if let Some((d, t)) = best(&mine_x, &xs) {
            out.0 += d;
            self.guides.push(Guide {
                vertical: true,
                pos: t,
            });
        }
        if let Some((d, t)) = best(&mine_y, &ys) {
            out.1 += d;
            self.guides.push(Guide {
                vertical: false,
                pos: t,
            });
        }
        out
    }

    fn resize(&mut self, id: u32, handle: (i8, i8), start: &Item, p: P) {
        let (sx, sy) = handle;
        let c0 = start.center();
        let rotated = rotate(p, c0, -start.rot);
        let (lx, ly) = (rotated.0 - c0.0, rotated.1 - c0.1);
        let (hw, hh) = (start.w / 2., start.h / 2.);
        let min = 8.;
        let (mut w, mut h) = (start.w, start.h);
        let (mut cx, mut cy) = (0., 0.);
        if sx != 0 {
            let s = sx as f32;
            w = (s * lx + hw).max(min);
            cx = -s * hw + s * w / 2.;
        }
        if sy != 0 {
            let s = sy as f32;
            h = (s * ly + hh).max(min);
            cy = -s * hh + s * h / 2.;
        }
        let nc = rotate((c0.0 + cx, c0.1 + cy), c0, start.rot);
        if let Some(it) = self.item_mut(id) {
            it.w = w;
            it.h = h;
            it.x = nc.0 - w / 2.;
            it.y = nc.1 - h / 2.;
            if it.kind == Kind::Text {
                if sy != 0 {
                    it.font = ((start.font as f32) * w / start.w.max(1.))
                        .round()
                        .clamp(8., 400.) as i32;
                }
                fit_text(it);
                it.y = if sy < 0 {
                    start.y + start.h - it.h
                } else {
                    start.y
                };
            }
        }
    }

    fn pointer_moved(&mut self, ev: &MouseMoveEvent) {
        let p = self.to_page(ev.position);
        self.pointer_page = Some(p);
        self.runtime
            .input_move(f32::from(ev.position.x), f32::from(ev.position.y));
        if ev.pressed_button != Some(MouseButton::Left) {
            self.pointer_released();
            return;
        }
        match self.drag.clone() {
            Drag::None => {}
            Drag::Move { id, last, raw } => {
                let raw = (raw.0 + p.0 - last.0, raw.1 + p.1 - last.1);
                let snapped = self.snap_move(id, raw);
                if let Some(it) = self.item_mut(id) {
                    it.x = snapped.0;
                    it.y = snapped.1;
                }
                self.drag = Drag::Move { id, last: p, raw };
            }
            Drag::Resize { id, handle, start } => self.resize(id, handle, &start, p),
            Drag::CanvasResize {
                handle,
                start,
                start_w,
                start_h,
                start_pan,
            } => {
                let dx = f32::from(ev.position.x - start.x) / self.zoom.max(0.05);
                let dy = f32::from(ev.position.y - start.y) / self.zoom.max(0.05);
                let w = if handle.0 != 0 {
                    (start_w + dx * handle.0 as f32).max(64.)
                } else {
                    start_w
                };
                let h = if handle.1 != 0 {
                    (start_h + dy * handle.1 as f32).max(64.)
                } else {
                    start_h
                };
                self.doc.page_w = w;
                self.doc.page_h = h;
                // The viewport centers the page. Compensate for that
                // centering so the page's top-left corner stays fixed while
                // the user drags an extending edge.
                self.pan = (
                    start_pan.0 + (w - start_w) * self.zoom / 2.,
                    start_pan.1 + (h - start_h) * self.zoom / 2.,
                );
                self.fit = false;
                self.vp_seen = (-1., -1.);
            }
            Drag::Rotate { id } => {
                if let Some(it) = self.item_mut(id) {
                    let c = it.center();
                    let mut a = (p.1 - c.1).atan2(p.0 - c.0).to_degrees() + 90.;
                    a = a.rem_euclid(360.);
                    for snap in [0., 45., 90., 135., 180., 225., 270., 315., 360.] {
                        if (a - snap).abs() < 4. {
                            a = snap % 360.;
                        }
                    }
                    it.rot = a;
                }
            }
            Drag::Create { id, start } => {
                if let Some(it) = self.item_mut(id) {
                    it.x = start.0.min(p.0);
                    it.y = start.1.min(p.1);
                    it.w = (start.0 - p.0).abs().max(1.);
                    it.h = (start.1 - p.1).abs().max(1.);
                    if it.kind == Kind::Line {
                        let x0 = if p.0 >= start.0 { 0. } else { 1. };
                        let y0 = if p.1 >= start.1 { 0. } else { 1. };
                        it.pts = vec![(x0, y0), (1. - x0, 1. - y0)];
                    }
                }
            }
            Drag::Pen { index, handle } => {
                if let Some(node) = self.pen_points.get_mut(index) {
                    match handle {
                        Some(PenHandle::In) => node.in_handle = p,
                        Some(PenHandle::Out) => node.out_handle = p,
                        None => {
                            let dx = p.0 - node.point.0;
                            let dy = p.1 - node.point.1;
                            node.out_handle = p;
                            node.in_handle = (node.point.0 - dx, node.point.1 - dy);
                        }
                    }
                }
            }
            Drag::Draw => {
                let far = match self.draft.last() {
                    Some(l) => ((l.0 - p.0).powi(2) + (l.1 - p.1).powi(2)).sqrt() > 2. / self.zoom,
                    None => true,
                };
                if far {
                    self.draft.push(p);
                }
            }
            Drag::Pan { last } => {
                self.pan.0 += f32::from(ev.position.x - last.x);
                self.pan.1 += f32::from(ev.position.y - last.y);
                self.fit = false;
                self.drag = Drag::Pan { last: ev.position };
            }
            Drag::Param(param) => self.set_from_x(param, ev.position.x),
            Drag::Marquee { start, .. } => {
                self.drag = Drag::Marquee { start, current: p };
            }
            Drag::PanelResize {
                side,
                start_x,
                start_w,
            } => {
                // Splitters live in window space, so the delta is raw
                // window pixels — no page/zoom conversion.
                let d = f32::from(ev.position.x - start_x);
                match side {
                    PanelSide::Left => self.left_w = (start_w + d).clamp(200., 460.),
                    PanelSide::Right => self.right_w = (start_w - d).clamp(260., 560.),
                }
            }
        }

        let dirty_id = match self.drag {
            Drag::Move { id, .. }
            | Drag::Resize { id, .. }
            | Drag::Rotate { id }
            | Drag::Create { id, .. } => Some(id),
            Drag::Param(_) => self.selected,
            _ => None,
        };
        if let Some(id) = dirty_id {
            if let Some(item) = self.doc.items.iter().find(|item| item.id == id).cloned() {
                let (x0, y0, x1, y1) = bounds_of(&world_points(&item));
                self.runtime
                    .mark_dirty_with_bounds(id, perf_kit::BvhAabb::new(x0, y0, x1, y1));
                self.runtime
                    .schedule_tessellation(id, self.cached_points(&item));
            }
        }
    }

    fn update_text_selection(&mut self, ev: &MouseMoveEvent) {
        if !self.text_selecting {
            return;
        }
        let Some(id) = self.editing else { return };
        let p = self.to_page(ev.position);
        if let Some(caret) = self.caret_at(id, p) {
            self.caret = caret;
            let a = self.text_selection_anchor;
            self.text_selection = (a != caret).then_some((a.min(caret), a.max(caret)));
        }
    }

    fn pointer_released(&mut self) {
        self.runtime.input_up();
        self.runtime.pop_temporary_tool();
        self.text_selecting = false;
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        self.guides.clear();
        // Typography slider drags (font size, line height, letter
        // spacing) mark `editor_style_dirty` in set_param; the next
        // render() pushes the new style into the embedded TextEditor.
        match drag {
            Drag::Move { .. } => {
                self.auto_expand_canvas();
                self.commit("Move");
            }
            Drag::Resize { .. } => {
                self.auto_expand_canvas();
                self.commit("Resize");
            }
            Drag::Rotate { .. } => {
                self.auto_expand_canvas();
                self.commit("Rotate");
            }
            Drag::Create { id, start } => self.finish_create(id, start),
            Drag::Draw => self.finish_draw(),
            Drag::Param(p) => self.commit(p.label()),
            Drag::CanvasResize { .. } => self.commit("Resize canvas"),
            Drag::Marquee { start, current } => self.finish_marquee(start, current),
            Drag::Pan { .. } | Drag::Pen { .. } | Drag::PanelResize { .. } | Drag::None => {}
        }
    }

    /// Selects every visible item whose bounding box intersects the marquee
    /// rectangle. Empty clicks/marquees leave the existing selection intact;
    /// Escape is the explicit deselect action.
    fn finish_marquee(&mut self, start: P, current: P) {
        // An export-region drag defines the crop rectangle instead of
        // selecting items.
        if self.export_region_active {
            self.export_region_active = false;
            let (x0, y0) = (start.0.min(current.0), start.1.min(current.1));
            let (x1, y1) = (start.0.max(current.0), start.1.max(current.1));
            if (x1 - x0) > 2. && (y1 - y0) > 2. {
                self.set_region_rect(x0, y0, x1, y1);
                self.notice = Some("Export region set".to_string());
            } else {
                self.notice = Some("Region too small".to_string());
            }
            return;
        }
        let (x0, y0) = (start.0.min(current.0), start.1.min(current.1));
        let (x1, y1) = (start.0.max(current.0), start.1.max(current.1));
        if (x1 - x0) < 4. / self.zoom || (y1 - y0) < 4. / self.zoom {
            return;
        }
        let region = perf_kit::BvhAabb::new(x0, y0, x1, y1);
        let candidates: HashSet<u32> = self.runtime.query_rect(region).into_iter().collect();
        let use_bvh = !self.runtime.is_bvh_empty();
        let mut hits: Vec<u32> = Vec::new();
        for it in self.doc.items.iter() {
            if it.hidden || (use_bvh && !candidates.contains(&it.id)) {
                continue;
            }
            let pts = world_points(it);
            let (bx0, by0, bx1, by1) = bounds_of(&pts);
            // BVH narrows candidates; exact bounds preserve existing behavior.
            if bx0 < x1 && bx1 > x0 && by0 < y1 && by1 > y0 {
                hits.push(it.id);
            }
        }
        // An empty click or an empty marquee must not unexpectedly erase the
        // current selection. Keep the selection stable; use Escape when the
        // user explicitly wants to deselect everything.
        if !hits.is_empty() {
            self.selected = hits.last().copied();
            self.selected_set = hits;
        }
    }

    fn finish_create(&mut self, id: u32, _start: P) {
        let Some(it) = self.doc.items.iter().find(|it| it.id == id) else {
            return;
        };
        let tiny = it.w < 6. && it.h < 6.;
        let label = it.kind.label().to_string();

        // A click is not a shape. Remove the temporary item instead of
        // inventing a default-sized object at the click position.
        if tiny {
            self.doc.items.retain(|it| it.id != id);
            if self.selected == Some(id) {
                self.selected = None;
            }
            self.selected_set.retain(|selected| *selected != id);
            return;
        }

        self.selected = Some(id);
        if !self.selected_set.contains(&id) {
            self.selected_set.push(id);
        }
        // Keep the Shapes tool active so another shape can be drawn without
        // switching tools or losing the Shapes panel.
        self.auto_expand_canvas();
        self.commit(&format!("Add {}", label.to_lowercase()));
    }

    fn finish_pen(&mut self, closed: bool) {
        let anchors = std::mem::take(&mut self.pen_points);
        self.draft.clear();
        if anchors.len() < 2 {
            return;
        }
        let mut points = pen_curve(&anchors);
        if closed {
            if let Some(first) = anchors.first() {
                points.push(first.point);
            }
        }
        let (x0, y0, x1, y1) = bounds_of(&points);
        let (w, h) = ((x1 - x0).max(1.), (y1 - y0).max(1.));
        let mut it = Item::new(Kind::Draw, x0, y0, w, h, self.color);
        it.line_w = self.brush.max(1);
        it.closed = closed;
        it.pts = points
            .iter()
            .map(|p| ((p.0 - x0) / w, (p.1 - y0) / h))
            .collect();
        let id = self.add_item(it);
        self.selected = Some(id);
        self.selected_set = vec![id];
        self.auto_expand_canvas();
        self.commit("Pen path");
    }

    fn finish_draw(&mut self) {
        let points = std::mem::take(&mut self.draft);
        if points.len() < 2 {
            return;
        }
        let (x0, y0, x1, y1) = bounds_of(&points);
        let (w, h) = ((x1 - x0).max(1.), (y1 - y0).max(1.));
        let mut it = Item::new(Kind::Draw, x0, y0, w, h, self.color);
        it.line_w = self.brush.max(1);
        it.pts = points
            .iter()
            .map(|p| ((p.0 - x0) / w, (p.1 - y0) / h))
            .collect();
        self.add_item(it);
        self.selected = None;
        self.auto_expand_canvas();
        self.commit("Draw");
    }
}

// ---------------------------------------------------------------- painting --

fn rect_at(x0: f32, y0: f32, x1: f32, y1: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x0), px(y0)),
        size: size(px((x1 - x0).max(0.)), px((y1 - y0).max(0.))),
    }
}

/// Fills and/or strokes a polyline whose points are relative to `origin`.
fn paint_poly(
    window: &mut Window,
    origin: P,
    pts: &[P],
    closed: bool,
    fill_c: Option<Hsla>,
    stroke_c: Option<(Hsla, f32)>,
) {
    let to_point = |p: &P| point(px(origin.0 + p.0), px(origin.1 + p.1));
    if let Some(c) = fill_c {
        if pts.len() >= 3 {
            let mut b = PathBuilder::fill();
            for (i, p) in pts.iter().enumerate() {
                if i == 0 {
                    b.move_to(to_point(p));
                } else {
                    b.line_to(to_point(p));
                }
            }
            b.close();
            if let Ok(path) = b.build() {
                window.paint_path(path, c);
            }
        }
    }
    if let Some((c, width)) = stroke_c {
        if pts.len() >= 2 {
            let mut b = PathBuilder::stroke(px(width.max(1.)));
            for (i, p) in pts.iter().enumerate() {
                if i == 0 {
                    b.move_to(to_point(p));
                } else {
                    b.line_to(to_point(p));
                }
            }
            if closed {
                b.close();
            }
            if let Ok(path) = b.build() {
                window.paint_path(path, c);
            }
        }
    }
}

/// Parameters of a soft drop shadow, all in screen pixels.
#[derive(Clone, Copy)]
struct ShadowSpec {
    color: Hsla,
    dx: f32,
    dy: f32,
    blur: f32,
}

/// Paints a cheap soft shadow behind a shape: a few concentric silhouettes
/// that grow with the blur radius and fade quadratically, offset by
/// (dx, dy). For open paths the silhouette is the stroked centreline
/// widened by the blur. No GPUI blur/filter API is used, so this works on
/// every backend and stays O(rings × points).
fn paint_shadow_poly(
    window: &mut Window,
    origin: P,
    pts: &[P],
    closed: bool,
    stroke_w: f32,
    sh: ShadowSpec,
) {
    if pts.len() < 2 {
        return;
    }
    const RINGS: usize = 5;
    // Centroid + extent, used to grow the silhouette proportionally.
    let (mut cx, mut cy) = (0., 0.);
    for p in pts {
        cx += p.0;
        cy += p.1;
    }
    let n = pts.len() as f32;
    let (cx, cy) = (cx / n, cy / n);
    let mut max_r = 0.5f32;
    for p in pts {
        max_r = max_r.max(((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt());
    }
    // How much one blur pixel grows the silhouette (relative to its size).
    let spread = (sh.blur * 0.9 / max_r).min(1.5);
    let base = sh.color.a * 0.32;
    for i in 0..RINGS {
        let t = i as f32 / (RINGS - 1) as f32; // 0 = on the silhouette, 1 = outermost
        let grow = 1. + spread * t;
        let alpha = base * (1. - t) * (1. - t);
        if alpha <= 0.004 {
            continue;
        }
        let layer: Vec<P> = pts
            .iter()
            .map(|p| {
                (
                    cx + (p.0 - cx) * grow + sh.dx,
                    cy + (p.1 - cy) * grow + sh.dy,
                )
            })
            .collect();
        let c = sh.color.opacity(alpha);
        if closed {
            paint_poly(window, origin, &layer, true, Some(c), None);
        } else {
            paint_poly(
                window,
                origin,
                &layer,
                false,
                None,
                Some((c, stroke_w * grow)),
            );
        }
    }
}

/// Paints a two-stop gradient inside an arbitrary polygon by layering
/// progressively transformed silhouettes on top of each other (GPUI paths
/// are solid-colour only). `from`/`to` already carry the item's opacity;
/// for the fade-out look the caller passes a `to` with alpha 0, and the
/// per-layer blend (`mix_alpha`) interpolates alpha too.
///
/// Radial: `from` ends up in the centre and `to` at the rim (matching
/// SVG's radialGradient stop order). Linear: `from` sits at the -angle
/// side and `to` at the +angle side (matching SVG's linearGradient
/// x1/y1→x2/y2 along the same angle).
#[allow(clippy::too_many_arguments)]
fn paint_gradient_poly(
    window: &mut Window,
    origin: P,
    pts: &[P],
    kind: GradKind,
    angle: i32,
    from: Hsla,
    to: Hsla,
) {
    if pts.len() < 3 {
        return;
    }
    const STEPS: usize = 12;
    let rad = angle as f32 * PI / 180.;
    let (ux, uy) = (rad.cos(), rad.sin());
    // Extreme of the projection onto the gradient axis, used to anchor
    // the linear layers at the far edge.
    let mut max_a = f32::MIN;
    for p in pts {
        max_a = max_a.max(p.0 * ux + p.1 * uy);
    }
    let (mut cx, mut cy) = (0., 0.);
    for p in pts {
        cx += p.0;
        cy += p.1;
    }
    let inv_n = 1. / pts.len() as f32;
    let (cx, cy) = (cx * inv_n, cy * inv_n);

    // Painted bottom-up: the first layer is the full silhouette, then
    // progressively narrower bands painted on top of it. (The previous
    // implementation iterated in reverse, so the final full-size layer
    // covered everything and the gradient rendered as a solid fill.)
    for step in 0..STEPS {
        let t = step as f32 / (STEPS - 1) as f32;
        let s = 1. - 0.92 * t;
        let layer: Vec<P> = match kind {
            GradKind::Radial => pts
                .iter()
                .map(|p| (cx + (p.0 - cx) * s, cy + (p.1 - cy) * s))
                .collect(),
            GradKind::Linear => pts
                .iter()
                .map(|p| {
                    let along = p.0 * ux + p.1 * uy;
                    let across = -p.0 * uy + p.1 * ux;
                    let new_along = max_a - (max_a - along) * s;
                    (ux * new_along - uy * across, uy * new_along + ux * across)
                })
                .collect(),
        };
        let c = match kind {
            GradKind::Radial => mix_alpha(to, from, t),
            GradKind::Linear => mix_alpha(from, to, t),
        };
        paint_poly(window, origin, &layer, true, Some(c), None);
    }
}

#[allow(clippy::too_many_arguments)]
/// Paints a light, adaptive layout grid inside the page. The spacing is
/// deliberately kept between roughly 8 and 64 screen pixels so the grid
/// remains useful at both zoomed-out and zoomed-in levels.
fn paint_grid(window: &mut Window, o: P, z: f32, page: P) {
    if z <= 0.0 {
        return;
    }
    let mut spacing = 32.0;
    while spacing * z < 8.0 {
        spacing *= 2.0;
    }
    while spacing * z > 64.0 && spacing > 4.0 {
        spacing *= 0.5;
    }

    let grid_color = color(TEAL).opacity(0.13);
    let line = 1.0_f32.max(z * 0.7);
    let columns = (page.0 / spacing).ceil() as usize;
    let rows = (page.1 / spacing).ceil() as usize;

    for i in 0..=columns {
        let x = (i as f32 * spacing).min(page.0) * z;
        window.paint_quad(fill(
            rect_at(
                o.0 + x - line * 0.5,
                o.1,
                o.0 + x + line * 0.5,
                o.1 + page.1 * z,
            ),
            grid_color,
        ));
    }
    for i in 0..=rows {
        let y = (i as f32 * spacing).min(page.1) * z;
        window.paint_quad(fill(
            rect_at(
                o.0,
                o.1 + y - line * 0.5,
                o.0 + page.0 * z,
                o.1 + y + line * 0.5,
            ),
            grid_color,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_overlay(
    window: &mut Window,
    o: P,
    z: f32,
    sel: Option<&Item>,
    // Other items in a multi-selection (their bounding boxes are drawn
    // without handles, like Canva's secondary selection outlines).
    secondary: &[Item],
    handles: bool,
    canvas_tool: bool,
    guides: &[Guide],
    page: P,
    draft: &[P],
    pen_points: &[PenPoint],
    draft_style: (Hsla, f32),
    // Active marquee rectangle in page coordinates, if any.
    marquee: Option<(P, P)>,
    // Persistent export region in page coordinates, if drawn.
    region: Option<(P, P)>,
) {
    if canvas_tool {
        let x0 = o.0;
        let y0 = o.1;
        let x1 = x0 + page.0 * z;
        let y1 = y0 + page.1 * z;
        window.paint_quad(
            fill(
                rect_at(x0 - 2., y0 - 2., x1 + 2., y1 + 2.),
                transparent_black(),
            )
            .border_widths(px(2.))
            .border_color(color(CANVAS_BLUE)),
        );
        for (x, y) in [(x1, (y0 + y1) / 2.), ((x0 + x1) / 2., y1), (x1, y1)] {
            window.paint_quad(
                fill(rect_at(x - 7., y - 7., x + 7., y + 7.), color(WHITE))
                    .border_widths(px(2.))
                    .border_color(color(CANVAS_BLUE)),
            );
        }
    }

    for g in guides {
        let (x0, y0, x1, y1) = if g.vertical {
            let x = o.0 + g.pos * z;
            (x - 0.75, o.1, x + 0.75, o.1 + page.1 * z)
        } else {
            let y = o.1 + g.pos * z;
            (o.0, y - 0.75, o.0 + page.0 * z, y + 0.75)
        };
        window.paint_quad(fill(rect_at(x0, y0, x1, y1), color(GUIDE)));
    }

    if draft.len() >= 2 {
        let pts: Vec<P> = draft.iter().map(|p| (p.0 * z, p.1 * z)).collect();
        paint_poly(window, o, &pts, false, None, Some(draft_style));
    }

    // Pen anchors and tangent handles remain visible while drawing. This is
    // intentionally painted above the preview path so the next edit target
    // is obvious instead of leaving the user guessing where points are.
    for node in pen_points {
        let anchor = (o.0 + node.point.0 * z, o.1 + node.point.1 * z);
        for handle in [node.in_handle, node.out_handle] {
            if (handle.0 - node.point.0).abs() > 0.1 || (handle.1 - node.point.1).abs() > 0.1 {
                paint_poly(
                    window,
                    (0., 0.),
                    &[anchor, (o.0 + handle.0 * z, o.1 + handle.1 * z)],
                    false,
                    None,
                    Some((color(TEAL), 1.2)),
                );
                let hx = o.0 + handle.0 * z;
                let hy = o.1 + handle.1 * z;
                window.paint_quad(
                    fill(rect_at(hx - 3., hy - 3., hx + 3., hy + 3.), color(WHITE))
                        .border_widths(px(1.))
                        .border_color(color(TEAL)),
                );
            }
        }
        window.paint_quad(
            fill(
                rect_at(anchor.0 - 5., anchor.1 - 5., anchor.0 + 5., anchor.1 + 5.),
                color(WHITE),
            )
            .border_widths(px(2.))
            .border_color(color(TEAL)),
        );
    }

    // Secondary selection outlines (multi-select).
    for it in secondary {
        let c = it.center();
        let corners = [
            (it.x, it.y),
            (it.x + it.w, it.y),
            (it.x + it.w, it.y + it.h),
            (it.x, it.y + it.h),
        ]
        .map(|p| {
            let r = rotate(p, c, it.rot);
            (r.0 * z, r.1 * z)
        });
        paint_poly(window, o, &corners, true, None, Some((color(TEAL), 1.5)));
    }

    // Marquee rubber-band rectangle.
    if let Some((s, c)) = marquee {
        let (x0, y0) = (s.0.min(c.0), s.1.min(c.1));
        let (x1, y1) = (s.0.max(c.0), s.1.max(c.1));
        let (rx0, ry0) = (o.0 + x0 * z, o.1 + y0 * z);
        let (rx1, ry1) = (o.0 + x1 * z, o.1 + y1 * z);
        window.paint_quad(
            fill(rect_at(rx0, ry0, rx1, ry1), color(TEAL).opacity(0.08))
                .border_widths(px(1.))
                .border_color(color(TEAL)),
        );
    }

    // Persistent export region (magenta).
    if let Some((s, c)) = region {
        let (x0, y0) = (s.0.min(c.0), s.1.min(c.1));
        let (x1, y1) = (s.0.max(c.0), s.1.max(c.1));
        let (rx0, ry0) = (o.0 + x0 * z, o.1 + y0 * z);
        let (rx1, ry1) = (o.0 + x1 * z, o.1 + y1 * z);
        window.paint_quad(
            fill(rect_at(rx0, ry0, rx1, ry1), color(GUIDE).opacity(0.05))
                .border_widths(px(1.25))
                .border_color(color(GUIDE)),
        );
    }

    let Some(it) = sel else { return };
    let c = it.center();
    let corners = [
        (it.x, it.y),
        (it.x + it.w, it.y),
        (it.x + it.w, it.y + it.h),
        (it.x, it.y + it.h),
    ]
    .map(|p| {
        let r = rotate(p, c, it.rot);
        (r.0 * z, r.1 * z)
    });
    paint_poly(window, o, &corners, true, None, Some((color(TEAL), 2.)));

    if !handles || it.locked {
        return;
    }
    let hp = handle_points(it, z);
    if let Some((_, rp)) = hp.iter().find(|(h, _)| *h == Handle::Rotate) {
        let top = rotate((c.0, c.1 - it.h / 2.), c, it.rot);
        paint_poly(
            window,
            o,
            &[(top.0 * z, top.1 * z), (rp.0 * z, rp.1 * z)],
            false,
            None,
            Some((color(TEAL), 2.)),
        );
    }
    for (h, p) in hp {
        let (sx, sy) = (o.0 + p.0 * z, o.1 + p.1 * z);
        let (half, round) = match h {
            Handle::Rotate => (9., 9.),
            Handle::Size(..) => (5.5, 2.),
        };
        window.paint_quad(
            fill(
                rect_at(sx - half, sy - half, sx + half, sy + half),
                color(WHITE),
            )
            .corner_radii(px(round))
            .border_widths(px(1.75))
            .border_color(color(TEAL)),
        );
    }
}

fn paint_track(bounds: Bounds<Pixels>, param: Param, t: f32, window: &mut Window) {
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let r = h / 2.;
    let horizontal = |a: u32, b: u32| {
        linear_gradient(
            90.,
            linear_color_stop(color(a), 0.),
            linear_color_stop(color(b), 1.),
        )
    };
    match param {
        Param::Brightness => window.paint_quad(
            fill(rect_at(x, y, x + w, y + h), horizontal(0x2b1d3f, 0xfaf1d6)).corner_radii(px(r)),
        ),
        Param::Saturation => window.paint_quad(
            fill(rect_at(x, y, x + w, y + h), horizontal(0xbdb3c7, 0xff6b3d)).corner_radii(px(r)),
        ),
        Param::Hue => {
            let stops = [0xff5a73, 0xf7b733, 0x8bd650, 0x2ec2bd, 0x5b8def, 0xa855f7];
            let n = stops.len() - 1;
            for i in 0..n {
                let x0 = x + w * i as f32 / n as f32;
                let x1 = x + w * (i + 1) as f32 / n as f32;
                let first = if i == 0 { r } else { 0. };
                let last = if i == n - 1 { r } else { 0. };
                let corners = Corners {
                    top_left: px(first),
                    bottom_left: px(first),
                    top_right: px(last),
                    bottom_right: px(last),
                };
                window.paint_quad(
                    fill(
                        rect_at(x0, y, x1 + 0.5, y + h),
                        horizontal(stops[i], stops[i + 1]),
                    )
                    .corner_radii(corners),
                );
            }
        }
        _ => {
            window
                .paint_quad(fill(rect_at(x, y, x + w, y + h), color(0xe3dfea)).corner_radii(px(r)));
            window
                .paint_quad(fill(rect_at(x, y, x + w * t, y + h), color(TEAL)).corner_radii(px(r)));
        }
    }
}

// ----------------------------------------------------------------- export --

fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
}

fn points_attr(pts: &[P]) -> String {
    pts.iter()
        .map(|p| format!("{:.1},{:.1}", p.0, p.1))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Serialises one text item to SVG, honouring per-range rich-text spans
/// (bold / italic / underline / strikethrough / colour) as nested tspans.
fn svg_text(it: &Item) -> String {
    let anchor = match it.align {
        TextAlign::Left => "start",
        TextAlign::Center => "middle",
        TextAlign::Right => "end",
    };
    let x = match it.align {
        TextAlign::Left => it.x,
        TextAlign::Center => it.x + it.w / 2.,
        TextAlign::Right => it.x + it.w,
    };
    let mut out = format!(
        "<text x='{:.1}' y='{:.1}' font-family='{}' font-size='{}' fill='{}' fill-opacity='{:.2}' text-anchor='{}' transform='rotate({:.2} {:.1} {:.1})' letter-spacing='{:.2}px'",
        x,
        it.y + it.font as f32,
        escape_xml(&it.font_family),
        it.font,
        hex_string(tuned(&it.tune, it.fill)),
        it.opacity as f32 / 100.,
        anchor,
        it.rot,
        it.x + it.w / 2.,
        it.y + it.h / 2.,
        it.letter_spacing * it.font as f32,
    );
    if it.bold {
        out.push_str(" font-weight='700'");
    }
    if it.italic {
        out.push_str(" font-style='italic'");
    }
    out.push('>');
    // Effective formatting at a byte offset: span override, else item base.
    let flags_at = |b: usize| -> (bool, bool, bool, bool, Option<u32>) {
        for s in &it.text_spans {
            if s.start <= b && b < s.end {
                return (s.bold, s.italic, s.underline, s.strikethrough, s.color);
            }
        }
        (it.bold, it.italic, it.underline, it.strikethrough, None)
    };
    let line_h = it.font as f32 * it.line_height;
    let mut byte = 0usize;
    for (li, line) in it.text.split('\n').enumerate() {
        let line_start = byte;
        let line_end = byte + line.len();
        byte = line_end + 1;
        let mut cuts = vec![line_start, line_end];
        for s in &it.text_spans {
            if s.start > line_start && s.start < line_end {
                cuts.push(s.start);
            }
            if s.end > line_start && s.end < line_end {
                cuts.push(s.end);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        let dy = if li == 0 { 0. } else { line_h };
        if cuts.len() < 2 {
            // Empty line: a spacer tspan keeps the line break.
            out.push_str(&format!("<tspan x='{x:.1}' dy='{dy:.1}'></tspan>"));
            continue;
        }
        for (si, pair) in cuts.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let (bold, italic, und, strike, fg) = flags_at(a);
            let mut attrs = String::new();
            if si == 0 {
                attrs.push_str(&format!(" x='{x:.1}' dy='{dy:.1}'"));
            }
            if bold {
                attrs.push_str(" font-weight='700'");
            }
            if italic {
                attrs.push_str(" font-style='italic'");
            }
            let deco = match (und, strike) {
                (true, true) => " underline line-through",
                (true, false) => " underline",
                (false, true) => " line-through",
                (false, false) => "",
            };
            if !deco.is_empty() {
                attrs.push_str(&format!(" text-decoration='{}'", deco.trim()));
            }
            if let Some(c) = fg {
                attrs.push_str(&format!(" fill='{}'", hex_string(color(c))));
            }
            out.push_str(&format!(
                "<tspan{attrs}>{}</tspan>",
                escape_xml(&it.text[a..b])
            ));
        }
    }
    out.push_str("</text>");
    out
}

/// Serialises one image item: the current (possibly edited) pixels are PNG-
/// encoded inline as a data URI; the display crop is reproduced with a
/// clip-path + a larger image rect, exactly like the canvas renderer.
/// When the item carries a drop shadow, a blurred rounded rect is emitted
/// behind the image (inside the rotation group) with an feGaussianBlur.
fn svg_image(it: &Item, assets: &[ImageAsset]) -> String {
    let Some(asset_id) = it.image_id else {
        return String::new();
    };
    let Some(asset) = assets.iter().find(|a| a.id == asset_id) else {
        return String::new();
    };
    let Some(pixels) = &asset.pixels else {
        return String::new();
    };
    let png = match png_bytes(pixels) {
        Ok(p) => p,
        Err(_) => return String::new(),
    };
    let uri = format!("data:image/png;base64,{}", b64_encode(&png));
    let (cl, ct, cr, cb) = it.image_crop;
    let vw = (1. - cl - cr).max(0.01);
    let vh = (1. - ct - cb).max(0.01);
    let full_w = it.w / vw;
    let full_h = it.h / vh;
    let rx = it.radius as f32 / 100. * (it.w.min(it.h) / 2.);
    let (rot_open, rot_close) = if it.rot.abs() > 0.01 {
        (
            format!(
                "<g transform='rotate({:.2} {:.1} {:.1})'>",
                it.rot,
                it.x + it.w / 2.,
                it.y + it.h / 2.
            ),
            "</g>",
        )
    } else {
        (String::new(), "")
    };
    let shadow_svg = if it.shadow {
        format!(
            "<defs><filter id='ish{id}' x='-50%' y='-50%' width='200%' height='200%'><feGaussianBlur stdDeviation='{b:.1}'/></filter></defs><rect x='{x:.1}' y='{y:.1}' width='{w:.1}' height='{h:.1}' rx='{rx:.1}' fill='#{c:06x}' fill-opacity='0.32' transform='translate({dx},{dy})' filter='url(#ish{id})'/>",
            id = it.id,
            x = it.x,
            y = it.y,
            w = it.w,
            h = it.h,
            rx = rx,
            c = it.shadow_color,
            b = it.shadow_blur,
            dx = it.shadow_dx,
            dy = it.shadow_dy,
        )
    } else {
        String::new()
    };
    format!(
        "{rot_open}{shadow}<defs><clipPath id='clip{id}'><rect x='{x:.1}' y='{y:.1}' width='{w:.1}' height='{h:.1}' rx='{rx:.1}'/></clipPath></defs><image href='{uri}' x='{ix:.1}' y='{iy:.1}' width='{fw:.1}' height='{fh:.1}' opacity='{op:.2}' clip-path='url(#clip{id})' preserveAspectRatio='none'/>{rot_close}",
        id = it.id,
        x = it.x,
        y = it.y,
        w = it.w,
        h = it.h,
        rx = rx,
        ix = it.x - cl * full_w,
        iy = it.y - ct * full_h,
        fw = full_w,
        fh = full_h,
        op = it.opacity as f32 / 100.,
        rot_open = rot_open,
        rot_close = rot_close,
        shadow = shadow_svg,
        uri = uri,
    )
}

/// The item bodies (no background rect), in page coordinates. `include`
/// limits the output to specific ids (selection export). Gradients become
/// real SVG `<linearGradient>`/`<radialGradient>` definitions and shadows
/// become blurred silhouettes with `feGaussianBlur`, so PNG/JPG exports
/// (which rasterise this SVG) stay identical to the canvas.
fn svg_body(doc: &Doc, assets: &[ImageAsset], include: Option<&[u32]>) -> String {
    let mut out = String::new();
    let mut defs = String::new();
    let mut shadows = String::new();
    for it in &doc.items {
        if it.hidden || it.kind == Kind::Group {
            continue;
        }
        if let Some(ids) = include {
            if !ids.contains(&it.id) {
                continue;
            }
        }
        let opacity = it.opacity as f32 / 100.;
        // Shadow defs + silhouette (text is intentionally excluded —
        // shadowing shaped text needs per-glyph filters; images emit
        // their own rotated shadow inside svg_image).
        if it.shadow && it.kind != Kind::Text && it.kind != Kind::Image {
            defs.push_str(&format!(
                "<filter id='sh{id}' x='-50%' y='-50%' width='200%' height='200%'><feGaussianBlur stdDeviation='{b:.1}'/></filter>",
                id = it.id,
                b = it.shadow_blur,
            ));
            if item_is_open(it) {
                shadows.push_str(&format!(
                    "<polyline points='{}' fill='none' stroke='#{c:06x}' stroke-opacity='0.32' stroke-width='{w}' stroke-linecap='round' stroke-linejoin='round' transform='translate({dx},{dy})' filter='url(#sh{id})'/>",
                    points_attr(&world_points(it)),
                    c = it.shadow_color,
                    w = it.line_w.max(1) + (it.shadow_blur as f32 * 0.35) as i32,
                    dx = it.shadow_dx,
                    dy = it.shadow_dy,
                    id = it.id,
                ));
            } else {
                shadows.push_str(&format!(
                    "<polygon points='{}' fill='#{c:06x}' fill-opacity='0.32' transform='translate({dx},{dy})' filter='url(#sh{id})'/>",
                    points_attr(&world_points(it)),
                    c = it.shadow_color,
                    dx = it.shadow_dx,
                    dy = it.shadow_dy,
                    id = it.id,
                ));
            }
        }
        if it.kind == Kind::Text {
            out.push_str(&svg_text(it));
        } else if it.kind == Kind::Image {
            out.push_str(&svg_image(it, assets));
        } else if item_is_open(it) {
            out.push_str(&format!(
                "<polyline points='{}' fill='none' stroke='{}' stroke-opacity='{:.2}' stroke-width='{}' stroke-linecap='round' stroke-linejoin='round'/>",
                points_attr(&world_points(it)),
                hex_string(tuned(&it.tune, it.fill)),
                opacity,
                it.line_w.max(1)
            ));
        } else {
            // Gradient fill: emit the definition once and reference it.
            let fill = if it.gradient {
                let from = hex_string(tuned(&it.tune, it.fill));
                let to = hex_string(tuned(&it.tune, it.gradient_to));
                let (a_from, a_to) = if it.gradient_fade {
                    (format!("{opacity:.2}"), "0".to_string())
                } else {
                    ("1".to_string(), "1".to_string())
                };
                if it.gradient_kind == GradKind::Radial {
                    defs.push_str(&format!(
                        "<radialGradient id='grad{id}'><stop offset='0%' stop-color='{from}' stop-opacity='{a_from}'/><stop offset='100%' stop-color='{to}' stop-opacity='{a_to}'/></radialGradient>",
                        id = it.id,
                    ));
                } else {
                    let r = it.gradient_angle as f32 * PI / 180.;
                    let (x1, y1) = (50. - 50. * r.cos(), 50. - 50. * r.sin());
                    let (x2, y2) = (50. + 50. * r.cos(), 50. + 50. * r.sin());
                    defs.push_str(&format!(
                        "<linearGradient id='grad{id}' x1='{x1:.1}%' y1='{y1:.1}%' x2='{x2:.1}%' y2='{y2:.1}%'><stop offset='0%' stop-color='{from}' stop-opacity='{a_from}'/><stop offset='100%' stop-color='{to}' stop-opacity='{a_to}'/></linearGradient>",
                        id = it.id,
                    ));
                }
                format!("url(#grad{})", it.id)
            } else {
                hex_string(tuned(&it.tune, it.fill))
            };
            // With fade gradients the item opacity is already encoded in
            // the stops, so the polygon itself stays fully opaque.
            let fill_op = if it.gradient && it.gradient_fade {
                1.
            } else {
                opacity
            };
            let stroke = if it.line_w > 0 {
                format!(
                    "stroke='{}' stroke-width='{}' stroke-linejoin='round'",
                    hex_string(tuned(&it.tune, it.outline)),
                    it.line_w
                )
            } else {
                "stroke='none'".to_string()
            };
            out.push_str(&format!(
                "<polygon points='{}' fill='{fill}' fill-opacity='{fill_op:.2}' {stroke}/>",
                points_attr(&world_points(it)),
            ));
        }
    }
    let mut body = String::new();
    if !defs.is_empty() {
        body.push_str(&format!("<defs>{defs}</defs>"));
    }
    body.push_str(&shadows);
    body.push_str(&out);
    body
}

/// Full-page SVG (Export → SVG).
fn export_svg(doc: &Doc, assets: &[ImageAsset]) -> String {
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w:.1}' height='{h:.1}' viewBox='0 0 {w:.1} {h:.1}'><rect width='{w:.1}' height='{h:.1}' fill='{bg}'/>{body}</svg>",
        w = doc.page_w,
        h = doc.page_h,
        bg = hex_string(color(doc.bg)),
        body = svg_body(doc, assets, None),
    )
}

/// SVG covering a rectangular region of the page (transparent background;
/// the viewBox windows into the page).
fn export_region_svg(doc: &Doc, assets: &[ImageAsset], region: (f32, f32, f32, f32)) -> String {
    let (x0, y0, x1, y1) = region;
    let w = (x1 - x0).max(1.);
    let h = (y1 - y0).max(1.);
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w:.1}' height='{h:.1}' viewBox='{x0:.1} {y0:.1} {w:.1} {h:.1}'>{body}</svg>",
        body = svg_body(doc, assets, None),
    )
}

/// SVG of the tight bounds around the given items, translated to the origin.
/// Returns (svg, width, height).
fn export_selection_svg(
    doc: &Doc,
    assets: &[ImageAsset],
    ids: &[u32],
) -> Option<(String, f32, f32)> {
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    for it in &doc.items {
        if it.hidden || it.kind == Kind::Group || !ids.contains(&it.id) {
            continue;
        }
        let pts = world_points(it);
        let (x0, y0, x1, y1) = bounds_of(&pts);
        let pad = if it.line_w > 0 { it.line_w as f32 } else { 0. };
        let (x0, y0, x1, y1) = (x0 - pad, y0 - pad, x1 + pad, y1 + pad);
        bounds = Some(match bounds {
            None => (x0, y0, x1, y1),
            Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
        });
    }
    let (x0, y0, x1, y1) = bounds?;
    let (w, h) = ((x1 - x0).max(1.), (y1 - y0).max(1.));
    let body = svg_body(doc, assets, Some(ids));
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w:.1}' height='{h:.1}' viewBox='0 0 {w:.1} {h:.1}'><g transform='translate({dx:.1},{dy:.1})'>{body}</g></svg>",
        w = w,
        h = h,
        dx = -x0,
        dy = -y0,
        body = body,
    );
    Some((svg, w, h))
}

// ------------------------------------------------------------------- views --

fn glyph(body: &str, size_px: Pixels, tint: Hsla) -> Icon {
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='currentColor' stroke-width='2' stroke-linecap='round' stroke-linejoin='round'>{body}</svg>"
    );
    Icon::default()
        .data(svg.as_bytes())
        .size(size_px)
        .text_color(tint)
}

impl Editor {
    fn column(&self) -> Div {
        div().w_full().flex().flex_col().gap(self.u(22.))
    }

    fn row(&self) -> Div {
        div().w_full().flex().flex_wrap().gap(self.u(8.))
    }

    fn heading(&self, title: &'static str, chip: Option<String>) -> Div {
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(self.u(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(INK))
                    .child(title),
            )
            .when_some(chip, |this, chip| {
                this.child(
                    div()
                        .h(self.u(32.))
                        .px(self.u(14.))
                        .rounded_full()
                        .bg(color(TEAL_SOFT))
                        .flex()
                        .items_center()
                        .gap(self.u(8.))
                        .text_size(self.u(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().size(self.u(10.)).rounded_full().bg(color(TEAL)))
                        .child(chip),
                )
            })
    }

    fn label(&self, text: &'static str) -> Div {
        div()
            .text_size(self.u(15.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(INK))
            .child(text)
    }

    fn section(&self, title: &'static str) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(self.u(10.))
            .child(self.label(title))
    }

    fn button(
        &self,
        id: (&'static str, usize),
        label: &'static str,
        active: bool,
    ) -> Stateful<Div> {
        let button = div()
            .id(id)
            .h(self.u(36.))
            .px(self.u(14.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(self.u(14.))
            .font_weight(FontWeight::MEDIUM)
            .bg(if active { color(INK) } else { color(CHIP) })
            .text_color(if active { color(WHITE) } else { color(INK) })
            .hover(|s| s.opacity(0.8))
            .child(label);
        with_tooltip(
            button,
            match label {
                "Fit page to window" | "Fit" => "Fit page · 0".to_string(),
                "Grid" => "Toggle grid".to_string(),
                "-" => "Zoom out · -".to_string(),
                "+" => "Zoom in · +".to_string(),
                _ => label.to_string(),
            },
        )
    }

    /// A square icon-only button used inside "legend" groups (Align,
    /// Arrange, Actions). The icon is the only content; there is no text
    /// label, matching the Canva toolbar style. `active` toggles the
    /// filled "pressed" state.
    fn icon_button(
        &self,
        id: (&'static str, usize),
        icon_body: &'static str,
        active: bool,
    ) -> Stateful<Div> {
        let tint = if active { color(WHITE) } else { color(INK) };
        let button = div()
            .id(id)
            .size(self.u(40.))
            .rounded(self.u(12.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if active { color(INK) } else { color(CHIP) })
            .hover(move |s| {
                s.bg(if active {
                    color(0x49345f)
                } else {
                    color(0xe9e3f1)
                })
            })
            .child(glyph(icon_body, self.u(20.), tint));
        with_tooltip(
            button,
            match (id.0, id.1) {
                ("tbold", _) | ("bold", _) => "Bold",
                ("tital", _) | ("ital", _) => "Italic",
                ("tund", _) | ("und", _) => "Underline",
                ("tstrike", _) => "Strikethrough",
                ("tclear", _) => "Clear formatting",
                ("talign", 0) => "Align left",
                ("talign", 1) => "Align center",
                ("talign", 2) => "Align right",
                ("arr", 0) => "Bring to front",
                ("arr", 1) => "Bring forward",
                ("arr", 2) => "Send backward",
                ("arr", 3) => "Send to back",
                ("align", 0) => "Align left",
                ("align", 1) => "Align center",
                ("align", 2) => "Align right",
                ("align", 3) => "Align top",
                ("align", 4) => "Align middle",
                ("align", 5) => "Align bottom",
                ("act", 0) => "Duplicate · Ctrl/Cmd+D",
                ("act", 1) | ("grp", 1) => "Lock / unlock",
                ("act", 2) | ("grp", 2) => "Show / hide",
                ("act", 3) | ("grp", 3) => "Delete · Delete",
                ("grp", 0) => "Ungroup · Ctrl/Cmd+Shift+G",
                ("img", 0) => "Rotate counter-clockwise",
                ("img", 1) => "Rotate clockwise",
                ("img", 2) => "Flip horizontally",
                ("img", 3) => "Flip vertically",
                ("img", 4) => "Grayscale",
                ("img", 5) => "Sepia",
                ("img", 6) => "Invert",
                ("img", 7) => "Reset image",
                ("img", 8) => "Brighten",
                ("img", 9) => "Darken",
                ("img", 10) => "Increase contrast",
                ("img", 11) => "Decrease contrast",
                ("img", 12) => "Shift hue",
                ("img", 13) => "Apply crop",
                ("img", 14) => "Duotone",
                ("img", 15) => "Grain",
                _ => "Action",
            },
        )
    }

    /// A legend group: a single header label with a row of icon-only
    /// buttons underneath. This is the "all options under one legend"
    /// layout the user asked for, matching Canva's property panel.
    fn legend(&self, title: &'static str) -> Div {
        self.section(title)
    }

    /// A collapsible section header (Figma/Illustrator style). Clicking
    /// toggles membership in `open_sections`; the content itself is added
    /// by the caller under `.when(self.section_open(key), …)`.
    fn disclosure(
        &self,
        key: &'static str,
        title: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let open = self.open_sections.contains(key);
        let control = div()
            .id(("disc", key.as_ptr() as usize))
            .w_full()
            .h(self.u(34.))
            .mt(self.u(6.))
            .flex()
            .items_center()
            .gap(self.u(6.))
            .cursor_pointer()
            .hover(|s| s.opacity(0.7))
            .on_click(on_click!(cx, move |e| {
                if e.open_sections.contains(key) {
                    e.open_sections.remove(key);
                } else {
                    e.open_sections.insert(key);
                }
            }))
            .child(glyph(
                if open {
                    ICON_TREE_EXPANDED
                } else {
                    ICON_TREE_COLLAPSED
                },
                self.u(13.),
                color(MUTED),
            ))
            .child(
                div()
                    .text_size(self.u(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(MUTED))
                    .child(title),
            );
        with_tooltip(control, title)
    }

    fn section_open(&self, key: &str) -> bool {
        self.open_sections.contains(key)
    }

    /// The pill track that hosts `seg` children — a segmented control,
    /// replacing rows of independent On/Off-style buttons.
    fn segmented(&self, id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .w_full()
            .flex()
            .gap(self.u(3.))
            .p(self.u(3.))
            .rounded(self.u(12.))
            .bg(color(CHIP))
    }

    /// One pill inside a `segmented` track. The active pill is dark;
    /// inactive pills blend into the track.
    fn seg(&self, id: (&'static str, usize), label: &'static str, active: bool) -> Stateful<Div> {
        let control = div()
            .id(id)
            .flex_1()
            .h(self.u(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(self.u(9.))
            .cursor_pointer()
            .text_size(self.u(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if active { color(WHITE) } else { color(INK) })
            .bg(if active {
                color(INK)
            } else {
                transparent_black()
            })
            .hover(move |s| {
                s.bg(if active {
                    color(0x49345f)
                } else {
                    color(0xe9e3f1)
                })
            })
            .child(label);
        with_tooltip(control, label)
    }

    /// A rounded container that visually groups a row of icon buttons
    /// into a single toolbar.
    fn toolbar(&self, id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .w_full()
            .flex()
            .flex_wrap()
            .gap(self.u(6.))
            .p(self.u(6.))
            .rounded(self.u(14.))
            .bg(color(CHIP))
    }

    /// A small round −/+ stepper button next to a slider, for precise
    /// keyboard-free adjustments.
    fn stepper(
        &self,
        id: (&'static str, usize),
        plus: bool,
        cx: &Context<Self>,
        param: Param,
        delta: i32,
    ) -> Stateful<Div> {
        let control = div()
            .id(id)
            .size(self.u(26.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(color(CHIP))
            .hover(move |s| s.bg(color(0xe9e3f1)))
            .text_size(self.u(15.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(INK))
            .child(if plus { "+" } else { "-" })
            .on_click(on_click!(cx, move |e| {
                let (lo, hi) = param.range();
                let v = e.param_value(param) + delta;
                e.set_param(param, v.clamp(lo, hi));
            }));
        with_tooltip(
            control,
            format!(
                "{} {}",
                if plus { "Increase" } else { "Decrease" },
                param.label()
            ),
        )
    }

    #[allow(dead_code)] // legacy palette grid, superseded by the ColorPicker
    fn swatches(&self, target: Swatch, cx: &Context<Self>) -> Div {
        let current = match target {
            Swatch::Fill => Some(self.selected_item().map(|i| i.fill).unwrap_or(self.color)),
            Swatch::Outline => self.selected_item().map(|i| i.outline),
            Swatch::Background => Some(self.doc.bg),
            Swatch::Shadow => self.selected_item().map(|i| i.shadow_color),
        };
        let base = match target {
            Swatch::Fill => 0,
            Swatch::Outline => 100,
            Swatch::Background => 200,
            Swatch::Shadow => 300,
        };
        self.row()
            .children(SWATCHES.iter().enumerate().map(|(i, &hex)| {
                let on = current == Some(hex);
                div()
                    .id(("swatch", base + i))
                    .size(self.u(28.))
                    .rounded_full()
                    .bg(color(hex))
                    .border_2()
                    .border_color(if on {
                        color(INK)
                    } else if hex == WHITE {
                        color(0xd8d3e0)
                    } else {
                        transparent_black()
                    })
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .on_click(on_click!(cx, |e, cx| e.apply_color(target, hex, cx)))
            }))
    }

    /// Builds a `ColorPicker` widget for the given colour target. The
    /// picker is backed by a persistent `ColorPickerState` entity so the
    /// user can type a hex code, use the HSLA sliders, or pick from the
    /// palette/wheel. When the user selects a colour, a `ColorPickerEvent::Change`
    /// is emitted; we subscribe to it and call `apply_color` to update
    /// the item.
    ///
    /// This replaces the old hardcoded 16-swatch grid with a full
    /// colour picker — the user can now make any colour.
    fn color_picker_for(&self, target: Swatch, _cx: &Context<Self>) -> Div {
        let state = match target {
            Swatch::Fill => self.fill_color_state.clone(),
            Swatch::Outline => self.outline_color_state.clone(),
            Swatch::Background => self.bg_color_state.clone(),
            Swatch::Shadow => self.shadow_color_state.clone(),
        };
        let Some(state) = state else {
            return self.row().child(
                div()
                    .text_size(self.u(14.))
                    .text_color(color(MUTED))
                    .child("Color picker unavailable"),
            );
        };
        // The subscription is set up once in `ensure_color_states` via
        // `cx.subscribe(&state, Self::on_*_color_change)`. We do NOT
        // subscribe here (that would create duplicates / loops). The
        // ColorPicker widget just renders the picker UI; when the user
        // picks a colour, the state emits a Change event and our
        // subscriber calls `apply_color`.
        self.row().child(
            div()
                .w_full()
                .child(ColorPicker::new(&state).label(match target {
                    Swatch::Fill => "Fill colour",
                    Swatch::Outline => "Outline colour",
                    Swatch::Background => "Background colour",
                    Swatch::Shadow => "Shadow colour",
                })),
        )
    }

    /// A slider row: label + live value chip on the first line, then a
    /// −/stepper · track · + stepper row. The drag plumbing (cell bounds
    /// capture + Drag::Param) is unchanged from the original slider.
    fn slider(&self, param: Param, cx: &Context<Self>) -> Div {
        let value = self.param_value(param);
        let (lo, hi) = param.range();
        let t = ((value - lo) as f32 / (hi - lo) as f32).clamp(0., 1.);
        let cell = self.tracks[param.index()].clone();
        let thumb = self.u(22.);
        let track_h = self.u(10.);
        let hit_h = self.u(30.);
        let step = param.step();

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(self.u(6.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .text_size(self.u(14.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color(INK))
                            .child(param.label()),
                    )
                    .child(
                        div()
                            .px(self.u(9.))
                            .h(self.u(22.))
                            .rounded(self.u(7.))
                            .bg(color(CHIP))
                            .flex()
                            .items_center()
                            .text_size(self.u(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(MUTED))
                            .child(param.format(value)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(self.u(8.))
                    .child(self.stepper(("step", param.index() * 2), false, cx, param, -step))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h(hit_h)
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |e, ev: &MouseDownEvent, _, cx| {
                                    e.drag = Drag::Param(param);
                                    e.set_from_x(param, ev.position.x);
                                    cx.notify();
                                }),
                            )
                            .child(
                                canvas(
                                    move |bounds, _, _| cell.set(bounds),
                                    move |bounds, _, window, _| {
                                        paint_track(bounds, param, t, window)
                                    },
                                )
                                .absolute()
                                .top((hit_h - track_h) / 2.)
                                .left(px(0.))
                                .w_full()
                                .h(track_h),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top((hit_h - thumb) / 2.)
                                    .left(relative(t))
                                    .ml(-(thumb / 2.))
                                    .size(thumb)
                                    .rounded_full()
                                    .bg(color(WHITE))
                                    .border_2()
                                    .border_color(color(INK)),
                            ),
                    )
                    .child(self.stepper(("step", param.index() * 2 + 1), true, cx, param, step)),
            )
    }

    fn look_button(&self, index: usize, look: Look, cx: &Context<Self>) -> impl IntoElement {
        let (a, b) = look.swatch();
        let selected = self
            .selected_item()
            .map(|i| i.tune.look == look)
            .unwrap_or(false);
        div()
            .id(("look", index))
            .flex()
            .flex_col()
            .items_center()
            .gap(self.u(6.))
            .cursor_pointer()
            .hover(|s| s.opacity(0.8))
            .tooltip(move |window, cx| Tooltip::new(look.label()).build(window, cx))
            .on_click(on_click!(cx, |e| e.set_look(look)))
            .child(
                div()
                    .size(self.u(50.))
                    .rounded_full()
                    .border_3()
                    .border_color(if selected {
                        color(INK)
                    } else {
                        transparent_black()
                    })
                    .p(px(2.))
                    .child(div().size_full().rounded_full().bg(linear_gradient(
                        135.,
                        linear_color_stop(color(a), 0.),
                        linear_color_stop(color(b), 1.),
                    ))),
            )
            .child(
                div()
                    .text_size(self.u(11.))
                    .text_color(color(MUTED))
                    .child(look.label()),
            )
    }

    // ----- side panels -----

    fn canvas_dimension_row(
        &self,
        dimension: CanvasDimension,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (index, label): (usize, &'static str) = match dimension {
            CanvasDimension::Width => (0usize, "Width"),
            CanvasDimension::Height => (1usize, "Height"),
        };
        let editing = self.canvas_dimension_editing == Some(dimension);
        let value = if editing {
            format!("{}▏", self.canvas_dimension_buf)
        } else {
            format!("{}", self.canvas_dimension_value(dimension).round() as i32)
        };
        with_tooltip(
            div()
                .id(("canvas-dimension", index))
                .w_full()
                .h(self.u(46.))
                .px(self.u(14.))
                .rounded(self.u(12.))
                .border_2()
                .border_color(if editing { color(TEAL) } else { color(CHIP) })
                .bg(if editing {
                    color(TEAL_SOFT)
                } else {
                    color(CHIP)
                })
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .hover(|s| s.border_color(color(TEAL)))
                .child(
                    div()
                        .text_size(self.u(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color(INK))
                        .child(label),
                )
                .child(
                    div()
                        .min_w(self.u(70.))
                        .text_right()
                        .text_size(self.u(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if editing {
                            color(TEAL_DARK)
                        } else {
                            color(INK)
                        })
                        .child(value),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |e, _: &MouseDownEvent, _, cx| {
                        e.begin_canvas_dimension_edit(dimension);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ),
            format!("Edit canvas {label}"),
        )
    }

    fn canvas_panel(&self, cx: &Context<Self>) -> Div {
        self.column()
            .child(self.heading("Canvas", None))
            .child(self.canvas_dimension_row(CanvasDimension::Width, cx))
            .child(self.canvas_dimension_row(CanvasDimension::Height, cx))
    }

    fn design_panel(&self, cx: &Context<Self>) -> Div {
        self.column()
            .child(self.heading(
                "Design",
                Some(format!(
                    "{} × {}",
                    self.doc.page_w as i32, self.doc.page_h as i32
                )),
            ))
            .child(self.section("Page size").child(self.row().children(
                PAGE_SIZES.iter().enumerate().map(|(i, &(name, w, h))| {
                    let active = self.doc.page_w == w && self.doc.page_h == h;
                    self.button(("page", i), name, active)
                        .on_click(on_click!(cx, |e| e.set_page(w, h)))
                }),
            )))
            .child(
                self.section("Canvas")
                    .child(
                        self.segmented("canvas-mode")
                            .child(
                                self.seg(("canvas-mode", 0), "Auto", self.auto_canvas)
                                    .on_click(on_click!(cx, |e| e.auto_canvas = true)),
                            )
                            .child(
                                self.seg(("canvas-mode", 1), "Manual", !self.auto_canvas)
                                    .on_click(on_click!(cx, |e| e.auto_canvas = false)),
                            ),
                    )
                    .child(
                        self.row()
                            .child(
                                self.button(("canvas", 0), "W +200", false)
                                    .on_click(on_click!(cx, |e| e.extend_canvas(200., 0.))),
                            )
                            .child(
                                self.button(("canvas", 1), "H +200", false)
                                    .on_click(on_click!(cx, |e| e.extend_canvas(0., 200.))),
                            )
                            .child(self.button(("canvas", 2), "Auto fit", false).on_click(
                                on_click!(cx, |e| {
                                    e.auto_expand_canvas();
                                    e.zoom_fit();
                                }),
                            )),
                    ),
            )
            .child(
                self.section("Background")
                    .child(self.color_picker_for(Swatch::Background, cx)),
            )
            .child(
                self.section("Images").child(
                    div()
                        .id("import-image")
                        .w_full()
                        .h(self.u(46.))
                        .px(self.u(14.))
                        .rounded(self.u(14.))
                        .bg(color(CHIP))
                        .flex()
                        .items_center()
                        .gap(self.u(10.))
                        .cursor_pointer()
                        .hover(|s| s.bg(color(0xe9e3f1)))
                        .tooltip(|window, cx| Tooltip::new("Import image").build(window, cx))
                        .child(glyph(ICON_UPLOAD, self.u(18.), color(INK)))
                        .child(
                            div()
                                .text_size(self.u(15.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(INK))
                                .child("Import image"),
                        )
                        .on_click(on_click!(cx, |e| e.import_image(None))),
                ),
            )
    }

    fn shapes_panel(&self, cx: &Context<Self>) -> Div {
        self.column()
            .child(self.heading("Shapes", None))
            .child(
                self.row().children(
                    SHAPES
                        .iter()
                        .enumerate()
                        .map(|(i, &(kind, radius))| self.shape_cell(i, kind, radius, cx)),
                ),
            )
            .child(
                self.section("Colour")
                    .child(self.color_picker_for(Swatch::Fill, cx)),
            )
    }

    fn shape_cell(
        &self,
        i: usize,
        kind: Kind,
        radius: i32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let on = self.shape_idx == i;
        let cell = self.u(30.);
        let side = f32::from(cell);
        div()
            .id(("shape", i))
            .size(self.u(52.))
            .rounded(self.u(14.))
            .bg(if on { color(TEAL_SOFT) } else { color(CHIP) })
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.opacity(0.8))
            .tooltip(move |window, cx| Tooltip::new(kind.label()).build(window, cx))
            .on_click(on_click!(cx, |e| e.choose_shape(i)))
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, window, _| {
                        let o = (f32::from(b.origin.x), f32::from(b.origin.y));
                        if kind == Kind::Line {
                            let pts = [(0., side), (side, 0.)];
                            paint_poly(window, o, &pts, false, None, Some((color(INK), 3.)));
                        } else {
                            let pts = local_outline(kind, side, side, radius);
                            paint_poly(window, o, &pts, true, Some(color(INK)), None);
                        }
                    },
                )
                .size(cell),
            )
    }

    fn text_panel(&self, cx: &Context<Self>) -> Div {
        let big = |id: usize, label: &'static str, size: f32, weight: FontWeight| {
            div()
                .id(("addtext", id))
                .w_full()
                .px(self.u(18.))
                .py(self.u(12.))
                .rounded(self.u(16.))
                .bg(color(CHIP))
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .text_size(self.u(size))
                .font_weight(weight)
                .text_color(color(INK))
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                .child(label)
        };
        self.column()
            .child(self.heading("Text", None))
            .child(
                big(0, "Add a heading", 28., FontWeight::BOLD).on_click(
                    on_click!(cx, |e| e.add_text(72, true, "Add a heading", None))
                ),
            )
            .child(
                big(1, "Add a subheading", 20., FontWeight::SEMIBOLD).on_click(on_click!(
                    cx,
                    |e| e.add_text(44, true, "Add a subheading", None)
                )),
            )
            .child(
                big(2, "Add body text", 15., FontWeight::NORMAL).on_click(on_click!(cx, |e| e
                    .add_text(28, false, "Add a little bit of body text", None))),
            )
            .child(
                self.section("Colour")
                    .child(self.color_picker_for(Swatch::Fill, cx)),
            )
    }

    fn draw_panel(&self, cx: &Context<Self>) -> Div {
        self.column()
            .child(self.heading("Draw", None))
            .child(
                self.section("Brush colour")
                    .child(self.color_picker_for(Swatch::Fill, cx)),
            )
            .child(self.slider(Param::Width, cx))
    }

    fn pen_panel(&self, cx: &Context<Self>) -> Div {
        self.column()
            .child(self.heading("Pen", None))
            .child(
                self.section("Stroke colour")
                    .child(self.color_picker_for(Swatch::Fill, cx)),
            )
            .child(self.slider(Param::Width, cx))
    }

    fn hand_panel(&self, cx: &Context<Self>) -> Div {
        self.column().child(self.heading("Hand", None)).child(
            self.button(("hand", 0), "Fit page to window", false)
                .on_click(on_click!(cx, |e| e.zoom_fit())),
        )
    }

    fn tune_panel(&self, cx: &Context<Self>) -> Div {
        let Some(it) = self.selected_item() else {
            return self.column().child(self.heading("Tune", None));
        };
        self.column()
            .child(self.heading("Tune", Some(it.kind.label().to_string())))
            .child(self.slider(Param::Brightness, cx))
            .child(self.slider(Param::Hue, cx))
            .child(self.slider(Param::Saturation, cx))
            .child(
                self.section("Look").child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .gap(self.u(6.))
                        .p(self.u(6.))
                        .rounded(self.u(14.))
                        .bg(color(CHIP))
                        .children(
                            Look::ALL
                                .iter()
                                .enumerate()
                                .map(|(i, look)| self.look_button(i, *look, cx)),
                        ),
                ),
            )
            .child(
                div()
                    .id("reset-tune")
                    .text_size(self.u(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(TEAL_DARK))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.7))
                    .child("Reset tune")
                    .tooltip(|window, cx| Tooltip::new("Reset adjustments").build(window, cx))
                    .on_click(on_click!(cx, |e| e.reset_tune())),
            )
    }

    /// The text-editing inspector. Shows a formatting toolbar for the
    /// selected text element: font size, B/I/U toggles, alignment,
    /// colour picker, and typography sliders. Text content editing
    /// happens on the canvas (double-click to edit); the inspector
    /// controls whole-element style.
    fn text_inspector(&self, cx: &Context<Self>) -> Div {
        let Some(it) = self.selected_item() else {
            return self.design_panel(cx);
        };
        if it.kind != Kind::Text {
            return self.props_panel(cx);
        }
        let locked = it.locked;
        let bold = self.text_flag_state(text_editor::StyleFlag::Bold, cx);
        let italic = self.text_flag_state(text_editor::StyleFlag::Italic, cx);
        let underline = self.text_flag_state(text_editor::StyleFlag::Underline, cx);
        let strikethrough = self.text_flag_state(text_editor::StyleFlag::Strikethrough, cx);
        let align = it.align;
        let current_family = it.font_family.clone();
        let align_icons: [(&'static str, TextAlign); 3] = [
            (ICON_ALIGN_LEFT, TextAlign::Left),
            (ICON_ALIGN_CENTER, TextAlign::Center),
            (ICON_ALIGN_RIGHT, TextAlign::Right),
        ];

        // Font family dropdown (cached + filtered).
        let font_filter = self.font_filter.clone();
        let font_dropdown_open = self.font_dropdown_open;
        let filtered_fonts: Vec<String> = if font_filter.is_empty() {
            self.font_cache.clone()
        } else {
            let lf = font_filter.to_lowercase();
            self.font_cache
                .iter()
                .filter(|f| f.to_lowercase().contains(&lf))
                .cloned()
                .collect()
        };
        let visible_fonts: Vec<String> = filtered_fonts.into_iter().take(40).collect();
        let font_toolbar = self.legend("Font family").child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(self.u(6.))
                .child(
                    div()
                        .id("font-filter-toggle")
                        .w_full()
                        .h(self.u(34.))
                        .px(self.u(12.))
                        .rounded(self.u(10.))
                        .bg(color(CHIP))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(color(0xe9e3f1)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(self.u(14.))
                                .text_color(if font_filter.is_empty() && !font_dropdown_open {
                                    color(MUTED)
                                } else {
                                    color(INK)
                                })
                                .child(if font_filter.is_empty() {
                                    current_family.clone()
                                } else {
                                    font_filter.clone()
                                }),
                        )
                        .child(glyph(ICON_SEARCH, self.u(16.), color(MUTED)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|e, _ev: &MouseDownEvent, _, cx| {
                                e.font_dropdown_open = !e.font_dropdown_open;
                                if !e.font_dropdown_open {
                                    e.font_filter.clear();
                                }
                                cx.notify();
                            }),
                        ),
                )
                .when(font_dropdown_open, |this| {
                    this.child(
                        div()
                            .w_full()
                            .max_h(self.u(200.))
                            .overflow_y_scrollbar()
                            .rounded(self.u(10.))
                            .bg(color(WHITE))
                            .border_2()
                            .border_color(color(0xe9e3f1))
                            .flex()
                            .flex_col()
                            .gap(self.u(2.))
                            .p(self.u(4.))
                            .children(visible_fonts.iter().enumerate().map(|(i, name)| {
                                let name = name.clone();
                                div()
                                    .id(("font-item", i))
                                    .w_full()
                                    .h(self.u(28.))
                                    .px(self.u(10.))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color(TEAL_SOFT)))
                                    .text_size(self.u(14.))
                                    .font_family(SharedString::from(name.clone()))
                                    .text_color(color(INK))
                                    .child(name.clone())
                                    .on_click(on_click!(cx, move |e, cx| {
                                        if let Some(id) = e.selected {
                                            if let Some(it) = e.item_mut(id) {
                                                it.font_family = name.clone();
                                                fit_text(it);
                                            }
                                            e.commit("Font family");
                                            e.sync_editor_style(cx);
                                        }
                                        e.font_dropdown_open = false;
                                        e.font_filter.clear();
                                    }))
                            })),
                    )
                }),
        );

        self.column()
            .child(self.heading("Text", Some(it.display_name())))
            // Font: family dropdown + B / I / U / S toggles. While the
            // text is being edited the toggles apply to the selected
            // range (rich text).
            .child(self.disclosure("font", "Font", cx))
            .when(self.section_open("font"), |p| {
                p.child(
                    self.column().child(font_toolbar).child(
                        div().pt(self.u(10.)).child(
                            self.toolbar("text-style").children([
                                self.icon_button(("tbold", 0), ICON_BOLD, bold)
                                    .on_click(on_click!(cx, |e, cx| e
                                        .apply_text_flag(text_editor::StyleFlag::Bold, cx))),
                                self.icon_button(("tital", 0), ICON_ITALIC, italic)
                                    .on_click(on_click!(cx, |e, cx| e
                                        .apply_text_flag(text_editor::StyleFlag::Italic, cx))),
                                self.icon_button(("tund", 0), ICON_UNDERLINE, underline)
                                    .on_click(on_click!(cx, |e, cx| e
                                        .apply_text_flag(text_editor::StyleFlag::Underline, cx))),
                                self.icon_button(("tstrike", 0), ICON_STRIKETHROUGH, strikethrough)
                                    .on_click(on_click!(cx, |e, cx| e.apply_text_flag(
                                        text_editor::StyleFlag::Strikethrough,
                                        cx
                                    ))),
                                self.icon_button(("tclear", 0), ICON_CLEAR_FORMAT, false)
                                    .on_click(on_click!(cx, |e, cx| e.clear_text_format(cx))),
                            ]),
                        ),
                    ),
                )
            })
            // Text alignment + colour
            .child(self.disclosure("alignment", "Alignment & colour", cx))
            .when(self.section_open("alignment"), |p| {
                p.child(
                    self.column()
                        .child(self.toolbar("text-align").children(
                            align_icons.iter().enumerate().map(|(i, (icon, a))| {
                                let a = *a;
                                self.icon_button(("talign", i), icon, align == a)
                                    .on_click(on_click!(cx, move |e, cx| e.set_align(a, cx)))
                            }),
                        ))
                        .child(
                            div()
                                .pt(self.u(10.))
                                .child(self.color_picker_for(Swatch::Fill, cx)),
                        ),
                )
            })
            // Typography sliders
            .child(self.disclosure("typography", "Typography", cx))
            .when(self.section_open("typography"), |p| {
                p.child(
                    self.column()
                        .child(self.slider(Param::FontSize, cx))
                        .child(self.slider(Param::LineHeight, cx))
                        .child(self.slider(Param::LetterSpacing, cx)),
                )
            })
            // Opacity
            .child(self.disclosure("effects", "Effects", cx))
            .when(self.section_open("effects"), |p| {
                p.child(self.slider(Param::Opacity, cx))
            })
            // Arrange + actions
            .child(self.disclosure("arrange", "Arrange", cx))
            .when(self.section_open("arrange"), |p| {
                p.child(
                    self.toolbar("arrange-bar").children([
                        self.icon_button(("arr", 0), ICON_TO_FRONT, false)
                            .on_click(on_click!(cx, |e| e.arrange(Some(true), None))),
                        self.icon_button(("arr", 1), ICON_FORWARD, false)
                            .on_click(on_click!(cx, |e| e.arrange(None, Some(true)))),
                        self.icon_button(("arr", 2), ICON_BACKWARD, false)
                            .on_click(on_click!(cx, |e| e.arrange(None, Some(false)))),
                        self.icon_button(("arr", 3), ICON_TO_BACK, false)
                            .on_click(on_click!(cx, |e| e.arrange(Some(false), None))),
                    ]),
                )
            })
            .child(self.disclosure("actions", "Actions", cx))
            .when(self.section_open("actions"), |p| {
                p.child(
                    self.toolbar("actions-bar").children([
                        self.icon_button(("act", 0), ICON_DUPLICATE, false)
                            .on_click(on_click!(cx, |e| e.duplicate())),
                        self.icon_button(
                            ("act", 1),
                            if locked { ICON_UNLOCK } else { ICON_LOCK },
                            locked,
                        )
                        .on_click(on_click!(cx, |e| e.toggle_lock())),
                        self.icon_button(("act", 2), ICON_EYE_OFF, false)
                            .on_click(on_click!(cx, |e| e.toggle_hidden())),
                        self.icon_button(("act", 3), ICON_DELETE, false)
                            .on_click(on_click!(cx, |e| e.delete_selected())),
                    ]),
                )
            })
            .child(self.export_section(cx))
    }

    fn props_panel(&self, cx: &Context<Self>) -> Div {
        let Some(it) = self.selected_item() else {
            return self.design_panel(cx);
        };
        let kind = it.kind;
        let locked = it.locked;
        let bold = it.bold;
        let italic = it.italic;
        let underline = it.underline;
        let open = item_is_open(it);
        let closed = !open && !matches!(kind, Kind::Text | Kind::Group | Kind::Image);
        let gradient_on = it.gradient;
        let grad_linear = it.gradient && it.gradient_kind == GradKind::Linear;
        let grad_radial = it.gradient && it.gradient_kind == GradKind::Radial;
        let grad_fade = it.gradient_fade;
        let shadow_on = it.shadow;
        // Alignment options as (icon, align) pairs — icon-only buttons
        // grouped in one toolbar.
        let align_buttons: [(&'static str, Align); 6] = [
            (ICON_ALIGN_LEFT, Align::Left),
            (ICON_ALIGN_CENTER, Align::Center),
            (ICON_ALIGN_RIGHT, Align::Right),
            (ICON_ALIGN_TOP, Align::Top),
            (ICON_ALIGN_MIDDLE, Align::Middle),
            (ICON_ALIGN_BOTTOM, Align::Bottom),
        ];

        self.column()
            .child(self.heading(
                "Edit",
                Some(if locked {
                    format!("{} · locked", kind.label())
                } else {
                    kind.label().to_string()
                }),
            ))
            .when(kind == Kind::Image, |panel| {
                panel.child(self.image_section(cx))
            })
            // Fill & gradient (closed shapes get the gradient controls).
            .when(kind != Kind::Image, |panel| {
                panel
                    .child(self.disclosure("fill", "Fill & gradient", cx))
                    .when(self.section_open("fill"), |p| {
                        p.child(
                            self.column()
                                .child(self.color_picker_for(Swatch::Fill, cx))
                                .when(closed, |p| {
                                    p.child(
                                        div().pt(self.u(10.)).child(
                                            self.segmented("grad-mode")
                                                .child(
                                                    self.seg(("gm", 0), "Off", !gradient_on)
                                                        .on_click(on_click!(cx, |e| e
                                                            .choose_gradient(None))),
                                                )
                                                .child(
                                                    self.seg(("gm", 1), "Linear", grad_linear)
                                                        .on_click(on_click!(cx, |e| e
                                                            .choose_gradient(Some(
                                                                GradKind::Linear
                                                            )))),
                                                )
                                                .child(
                                                    self.seg(("gm", 2), "Radial", grad_radial)
                                                        .on_click(on_click!(cx, |e| e
                                                            .choose_gradient(Some(
                                                                GradKind::Radial
                                                            )))),
                                                ),
                                        ),
                                    )
                                    .when(gradient_on, |p| {
                                        p.child(
                                            div().pt(self.u(10.)).child(
                                                self.segmented("grad-fade")
                                                    .child(
                                                        self.seg(("gf", 0), "Solid", !grad_fade)
                                                            .on_click(on_click!(cx, |e| e
                                                                .set_gradient_fade(false))),
                                                    )
                                                    .child(
                                                        self.seg(("gf", 1), "Fade", grad_fade)
                                                            .on_click(on_click!(cx, |e| e
                                                                .set_gradient_fade(true))),
                                                    ),
                                            ),
                                        )
                                        .when(
                                            grad_linear,
                                            |p| {
                                                p.child(
                                                    div().pt(self.u(10.)).child(
                                                        self.slider(Param::GradientAngle, cx),
                                                    ),
                                                )
                                            },
                                        )
                                    })
                                }),
                        )
                    })
            })
            // Stroke / line width.
            .when(open || closed, |panel| {
                panel.child(self.disclosure("stroke", "Stroke", cx)).when(
                    self.section_open("stroke"),
                    |p| {
                        p.child(self.column().child(self.slider(Param::Width, cx)).when(
                            closed,
                            |p| {
                                p.child(
                                    div()
                                        .pt(self.u(10.))
                                        .child(self.color_picker_for(Swatch::Outline, cx)),
                                )
                            },
                        ))
                    },
                )
            })
            // Typography (text items only reach here through the props
            // fallback path; the dedicated text inspector is richer).
            .when(kind == Kind::Text, |panel| {
                panel
                    .child(self.disclosure("typography", "Typography", cx))
                    .when(self.section_open("typography"), |p| {
                        p.child(
                            self.column().child(self.slider(Param::FontSize, cx)).child(
                                self.toolbar("text-style").children([
                                    self.icon_button(("bold", 0), ICON_BOLD, bold)
                                        .on_click(on_click!(cx, |e, cx| e.toggle_bold(cx))),
                                    self.icon_button(("ital", 0), ICON_ITALIC, italic)
                                        .on_click(on_click!(cx, |e, cx| e.toggle_italic(cx))),
                                    self.icon_button(("und", 0), ICON_UNDERLINE, underline)
                                        .on_click(on_click!(cx, |e, cx| e.toggle_underline(cx))),
                                ]),
                            ),
                        )
                    })
            })
            // Effects: opacity + drop shadow.
            .child(self.disclosure("effects", "Effects", cx))
            .when(self.section_open("effects"), |p| {
                p.child(self.column().child(self.slider(Param::Opacity, cx)).when(
                    kind != Kind::Text,
                    |p| {
                        p.child(
                            div().pt(self.u(10.)).child(
                                self.segmented("shadow-mode")
                                    .child(
                                        self.seg(("sm", 0), "No shadow", !shadow_on)
                                            .on_click(on_click!(cx, |e| e.set_shadow(false))),
                                    )
                                    .child(
                                        self.seg(("sm", 1), "Drop shadow", shadow_on)
                                            .on_click(on_click!(cx, |e| e.set_shadow(true))),
                                    ),
                            ),
                        )
                        .when(shadow_on, |p| {
                            p.child(
                                self.column()
                                    .child(
                                        div()
                                            .pt(self.u(10.))
                                            .child(self.slider(Param::ShadowBlur, cx)),
                                    )
                                    .child(self.slider(Param::ShadowOffX, cx))
                                    .child(self.slider(Param::ShadowOffY, cx))
                                    .child(
                                        div()
                                            .pt(self.u(10.))
                                            .child(self.color_picker_for(Swatch::Shadow, cx)),
                                    ),
                            )
                        })
                    },
                ))
            })
            // Corner radius.
            .when(kind == Kind::Rect || kind == Kind::Image, |panel| {
                panel
                    .child(self.disclosure("corners", "Corners", cx))
                    .when(self.section_open("corners"), |p| {
                        p.child(self.slider(Param::Radius, cx))
                    })
            })
            // Arrange: four icon-only buttons in a toolbar.
            .child(self.disclosure("arrange", "Arrange", cx))
            .when(self.section_open("arrange"), |p| {
                p.child(
                    self.toolbar("arrange-bar").children([
                        self.icon_button(("arr", 0), ICON_TO_FRONT, false)
                            .on_click(on_click!(cx, |e| e.arrange(Some(true), None))),
                        self.icon_button(("arr", 1), ICON_FORWARD, false)
                            .on_click(on_click!(cx, |e| e.arrange(None, Some(true)))),
                        self.icon_button(("arr", 2), ICON_BACKWARD, false)
                            .on_click(on_click!(cx, |e| e.arrange(None, Some(false)))),
                        self.icon_button(("arr", 3), ICON_TO_BACK, false)
                            .on_click(on_click!(cx, |e| e.arrange(Some(false), None))),
                    ]),
                )
            })
            // Align: six icon-only buttons in a toolbar.
            .child(self.disclosure("align", "Align to page", cx))
            .when(self.section_open("align"), |p| {
                p.child(
                    self.toolbar("align-bar")
                        .children(align_buttons.iter().enumerate().map(|(i, (icon, how))| {
                            let how = *how;
                            self.icon_button(("align", i), icon, false)
                                .on_click(on_click!(cx, move |e| e.align(how)))
                        })),
                )
            })
            // Actions: duplicate / lock / hide / delete icons.
            .child(self.disclosure("actions", "Actions", cx))
            .when(self.section_open("actions"), |p| {
                p.child(
                    self.toolbar("actions-bar").children([
                        self.icon_button(("act", 0), ICON_DUPLICATE, false)
                            .on_click(on_click!(cx, |e| e.duplicate())),
                        self.icon_button(
                            ("act", 1),
                            if locked { ICON_UNLOCK } else { ICON_LOCK },
                            locked,
                        )
                        .on_click(on_click!(cx, |e| e.toggle_lock())),
                        self.icon_button(("act", 2), ICON_EYE_OFF, false)
                            .on_click(on_click!(cx, |e| e.toggle_hidden())),
                        self.icon_button(("act", 3), ICON_DELETE, false)
                            .on_click(on_click!(cx, |e| e.delete_selected())),
                    ]),
                )
            })
            .child(self.export_section(cx))
    }

    /// Image editing section of the inspector (Kind::Image): transform,
    /// filters (including Duotone and Grain), crop. Every edit writes new
    /// pixels into the asset; Reset restores the original file.
    fn image_section(&self, cx: &Context<Self>) -> Div {
        let has_crop = self
            .selected_item()
            .map(|it| it.image_crop != (0., 0., 0., 0.))
            .unwrap_or(false);
        self.column()
            // Transform: rotate + flip in one toolbar.
            .child(self.disclosure("transform", "Transform", cx))
            .when(self.section_open("transform"), |p| {
                p.child(
                    self.toolbar("img-transform").children([
                        self.icon_button(("img", 0), ICON_ROTATE_CCW, false)
                            .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Rotate270))),
                        self.icon_button(("img", 1), ICON_ROTATE_CW, false)
                            .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Rotate90))),
                        self.icon_button(("img", 2), ICON_FLIP_H, false)
                            .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::FlipH))),
                        self.icon_button(("img", 3), ICON_FLIP_V, false)
                            .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::FlipV))),
                    ]),
                )
            })
            // Filters: grayscale / sepia / invert / duotone / grain /
            // brightness / contrast / hue — grouped in one toolbar, plus
            // Reset below it.
            .child(self.disclosure("filters", "Filters", cx))
            .when(self.section_open("filters"), |p| {
                p.child(
                    self.toolbar("img-filters")
                        .children([
                            self.icon_button(("img", 4), ICON_CONTRAST, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Grayscale))),
                            self.icon_button(("img", 5), ICON_DROPLET, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Sepia))),
                            self.icon_button(("img", 6), ICON_INVERT, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Invert))),
                            self.icon_button(("img", 14), ICON_DUOTONE, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Duotone))),
                            self.icon_button(("img", 15), ICON_GRAIN, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Grain))),
                        ])
                        .child(div().w_full().h(px(1.)).bg(color(0xe9e3f1)))
                        .children([
                            self.icon_button(("img", 8), ICON_SUN, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Brighten))),
                            self.icon_button(("img", 9), ICON_MOON, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Darken))),
                            self.icon_button(("img", 10), ICON_PLUS_CIRCLE, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::ContrastUp))),
                            self.icon_button(("img", 11), ICON_MINUS_CIRCLE, false)
                                .on_click(
                                    on_click!(cx, |e| e.apply_image_op(ImageOp::ContrastDown))
                                ),
                            self.icon_button(("img", 12), ICON_PALETTE, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::HueShift))),
                            self.icon_button(("img", 7), ICON_HISTORY, false)
                                .on_click(on_click!(cx, |e| e.apply_image_op(ImageOp::Reset))),
                        ]),
                )
            })
            // Crop: four sliders + bake/clear.
            .child(self.disclosure("crop", "Crop", cx))
            .when(self.section_open("crop"), |p| {
                p.child(
                    self.column()
                        .child(self.slider(Param::ImageCropL, cx))
                        .child(self.slider(Param::ImageCropT, cx))
                        .child(self.slider(Param::ImageCropR, cx))
                        .child(self.slider(Param::ImageCropB, cx))
                        .child(
                            self.row().child(
                                self.icon_button(("img", 13), ICON_CROP, has_crop).on_click(
                                    on_click!(cx, |e| e.apply_image_op(ImageOp::ApplyCrop)),
                                ),
                            ),
                        )
                        .child(
                            self.button(("imgcrop", 1), "Clear crop", false)
                                .on_click(on_click!(cx, |e| e.clear_image_crop())),
                        ),
                )
            })
    }

    /// Shared "Export image" section of the inspector: export the selected
    /// objects — or a drawn region of the canvas — as SVG / PNG / JPG.
    fn export_section(&self, cx: &Context<Self>) -> Div {
        let objects = self.export_scope_objects;
        let has_region = self.export_region.is_some();
        let active = self.export_region_active;
        self.column()
            .child(self.disclosure("export", "Export image", cx))
            .when(self.section_open("export"), |p| {
                p.child(
                    self.column()
                        .child(
                            self.segmented("ex-scope")
                                .child(
                                    self.seg(("exs", 0), "Objects", objects)
                                        .on_click(on_click!(cx, |e| e.export_scope_objects = true)),
                                )
                                .child(
                                    self.seg(("exs", 1), "Region", !objects)
                                        .on_click(on_click!(cx, |e| e.export_scope_objects = false)),
                                ),
                        )
                        .when(!objects, |p| {
                            p.child(
                                div().pt(self.u(10.)).child(
                                    self.row()
                                        .child(
                                            self.button(
                                                ("exreg", 0),
                                                if active {
                                                    "Drawing…"
                                                } else {
                                                    "Draw region"
                                                },
                                                active,
                                            )
                                            .on_click(on_click!(cx, |e| {
                                                e.export_region_active =
                                                    !e.export_region_active;
                                                if e.export_region_active {
                                                    e.notice = None;
                                                }
                                            })),
                                        )
                                        .when(has_region, |row| {
                                            row.child(
                                                self.button(("exreg", 1), "Re-draw", false)
                                                    .on_click(on_click!(
                                                        cx,
                                                        |e| e.export_region_active = true
                                                    )),
                                            )
                                            .child(
                                                self.button(
                                                    ("exreg", 2),
                                                    "From selection",
                                                    false,
                                                )
                                                .on_click(on_click!(
                                                    cx,
                                                    |e| e.region_from_selection()
                                                )),
                                            )
                                            .child(
                                                self.button(("exreg", 3), "Clear", false)
                                                    .on_click(on_click!(
                                                        cx,
                                                        |e| e.export_region = None
                                                    )),
                                            )
                                        }),
                                ),
                            )
                            .when(has_region, |p| {
                                p.child(
                                    self.column()
                                        .child(self.slider(Param::RegionX, cx))
                                        .child(self.slider(Param::RegionY, cx))
                                        .child(self.slider(Param::RegionW, cx))
                                        .child(self.slider(Param::RegionH, cx)),
                                )
                            })
                        })
                        .child(
                            div().pt(self.u(10.)).child(
                                self.segmented("ex-fmt")
                                    .child(
                                        self.seg(("exf", 0), "SVG", false)
                                            .on_click(on_click!(cx, |e| e.do_export(ExportFormat::Svg))),
                                    )
                                    .child(
                                        self.seg(("exf", 1), "PNG", false)
                                            .on_click(on_click!(cx, |e| e.do_export(ExportFormat::Png))),
                                    )
                                    .child(
                                        self.seg(("exf", 2), "JPG", false)
                                            .on_click(on_click!(cx, |e| e.do_export(ExportFormat::Jpg))),
                                    ),
                            ),
                        )
                        ,
                )
            })
    }

    /// The drag handle between a docked panel and the canvas. Dragging
    /// resizes the panel (Illustrator-style); double-click resets it to
    /// its default width. Uses the existing canvas drag plumbing
    /// (`Drag::PanelResize`), so the root mouse-move/up handlers drive it
    /// for free.
    fn panel_splitter(&self, side: PanelSide, cx: &Context<Self>) -> impl IntoElement {
        let grip = div()
            .w(self.u(4.))
            .h(self.u(46.))
            .rounded_full()
            .bg(color(0xd8d3e0));
        div()
            .id(match side {
                PanelSide::Left => "split-left",
                PanelSide::Right => "split-right",
            })
            .w(self.u(16.))
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |s| s.bg(color(0xe3dfea)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |e, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        // Double-click: reset to the default width.
                        match side {
                            PanelSide::Left => e.left_w = 290.,
                            PanelSide::Right => e.right_w = 340.,
                        }
                    } else {
                        e.drag = Drag::PanelResize {
                            side,
                            start_x: ev.position.x,
                            start_w: match side {
                                PanelSide::Left => e.left_w,
                                PanelSide::Right => e.right_w,
                            },
                        };
                    }
                    // The canvas's own pointer_down must not also run —
                    // the splitter is not part of the page.
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(grip)
    }

    fn side_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        // The inspector (right panel) is only shown after an explicit
        // double-click on an object. Ordinary selection leaves the active
        // tool panel visible.
        let body = if self.inspector_open {
            if let Some(it) = self.selected_item() {
                if it.kind == Kind::Text {
                    self.text_inspector(cx)
                } else if it.kind == Kind::Group {
                    self.group_inspector(cx)
                } else {
                    self.props_panel(cx)
                }
            } else {
                self.design_panel(cx)
            }
        } else {
            match self.tool {
                Tool::Shapes => self.shapes_panel(cx),
                Tool::Text => self.text_panel(cx),
                Tool::Draw => self.draw_panel(cx),
                Tool::Pen => self.pen_panel(cx),
                Tool::Hand => self.hand_panel(cx),
                Tool::Tune => self.tune_panel(cx),
                Tool::Canvas => self.canvas_panel(cx),
                Tool::Select => self.design_panel(cx),
            }
        };
        div()
            .id("panel")
            .w(px(self.right_w))
            .flex_none()
            .h_full()
            .rounded(self.u(30.))
            .bg(color(WHITE))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .p(self.u(28.))
                    .overflow_y_scrollbar()
                    .child(body),
            )
    }

    /// Slim inspector for group nodes — arrange + ungroup + actions only.
    fn group_inspector(&self, cx: &Context<Self>) -> Div {
        let Some(it) = self.selected_item() else {
            return self.design_panel(cx);
        };
        let locked = it.locked;
        self.column()
            .child(self.heading("Group", Some(it.display_name())))
            .child(self.disclosure("arrange", "Arrange", cx))
            .when(self.section_open("arrange"), |p| {
                p.child(
                    self.toolbar("arrange-bar").children([
                        self.icon_button(("arr", 0), ICON_TO_FRONT, false)
                            .on_click(on_click!(cx, |e| e.arrange(Some(true), None))),
                        self.icon_button(("arr", 1), ICON_FORWARD, false)
                            .on_click(on_click!(cx, |e| e.arrange(None, Some(true)))),
                        self.icon_button(("arr", 2), ICON_BACKWARD, false)
                            .on_click(on_click!(cx, |e| e.arrange(None, Some(false)))),
                        self.icon_button(("arr", 3), ICON_TO_BACK, false)
                            .on_click(on_click!(cx, |e| e.arrange(Some(false), None))),
                    ]),
                )
            })
            .child(self.disclosure("actions", "Actions", cx))
            .when(self.section_open("actions"), |p| {
                p.child(
                    self.toolbar("actions-bar").children([
                        self.icon_button(("grp", 0), ICON_UNGROUP, false)
                            .on_click(on_click!(cx, |e| e.ungroup_selected())),
                        self.icon_button(
                            ("grp", 1),
                            if locked { ICON_UNLOCK } else { ICON_LOCK },
                            locked,
                        )
                        .on_click(on_click!(cx, |e| e.toggle_lock())),
                        self.icon_button(("grp", 2), ICON_EYE_OFF, false)
                            .on_click(on_click!(cx, |e| e.toggle_hidden())),
                        self.icon_button(("grp", 3), ICON_DELETE, false)
                            .on_click(on_click!(cx, |e| e.delete_selected())),
                    ]),
                )
            })
            .child(self.export_section(cx))
    }

    // ----- object tree (Godot-style scene graph on the left) -----

    fn canvas_tree_row(&self, cx: &Context<Self>) -> Stateful<Div> {
        let active = self.selected.is_none() && self.selected_set.is_empty();
        with_tooltip(
            div()
                .id("canvas-root")
                .w_full()
                .h(self.u(38.))
                .px(self.u(8.))
                .rounded(self.u(10.))
                .flex()
                .items_center()
                .gap(self.u(8.))
                .cursor_pointer()
                .bg(if active {
                    color(TEAL_SOFT)
                } else {
                    transparent_black()
                })
                .hover(|s| s.bg(color(CHIP)))
                .child(glyph(ICON_SCENE_TREE, self.u(19.), color(INK)))
                .child(
                    div()
                        .text_size(self.u(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(INK))
                        .child("Canvas"),
                )
                .on_click(on_click!(cx, |e| e.clear_canvas_selection())),
            "Canvas · clear selection",
        )
    }

    fn object_tree_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        // Build the visible tree rows (depth-first, skipping collapsed
        // children). The list is shown root-first, matching Godot's
        // scene tree where the first child is at the top.
        let filter = self.object_filter.trim().to_lowercase();
        let tree: Vec<(u32, usize)> = if filter.is_empty() {
            self.visible_tree()
        } else {
            // When filtering, flatten the tree and show only matching
            // rows (depth becomes 0 since hierarchy is collapsed).
            self.doc
                .items
                .iter()
                .rev()
                .filter(|it| {
                    it.display_name().to_lowercase().contains(&filter)
                        || it.kind.label().to_lowercase().contains(&filter)
                })
                .map(|it| (it.id, 0))
                .collect()
        };

        let header = self
            .column()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(self.u(10.))
                            .child(glyph(ICON_SCENE_TREE, self.u(22.), color(INK)))
                            .child(
                                div()
                                    .text_size(self.u(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(INK))
                                    .child("Objects"),
                            ),
                    )
                    .child(
                        div()
                            .px(self.u(12.))
                            .h(self.u(28.))
                            .rounded_full()
                            .bg(color(CHIP))
                            .flex()
                            .items_center()
                            .text_size(self.u(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color(MUTED))
                            .child(format!("{}", self.doc.items.len())),
                    ),
            )
            // Search filter for object nodes.
            .child(
                div()
                    .id("object-filter")
                    .w_full()
                    .h(self.u(38.))
                    .px(self.u(14.))
                    .rounded(self.u(12.))
                    .bg(if self.filtering {
                        color(TEAL_SOFT)
                    } else {
                        color(CHIP)
                    })
                    .border_2()
                    .border_color(if self.filtering {
                        color(TEAL)
                    } else {
                        transparent_black()
                    })
                    .flex()
                    .items_center()
                    .gap(self.u(10.))
                    .child(glyph(ICON_SEARCH, self.u(18.), color(MUTED)))
                    .child(
                        div()
                            .flex_1()
                            .text_size(self.u(14.))
                            .text_color(if self.object_filter.is_empty() && !self.filtering {
                                color(MUTED)
                            } else {
                                color(INK)
                            })
                            .child(if self.object_filter.is_empty() {
                                if self.filtering {
                                    "\u{2502}".to_string()
                                } else {
                                    "Filter objects…".to_string()
                                }
                            } else {
                                self.object_filter.clone()
                            }),
                    )
                    .when(!self.object_filter.is_empty() || self.filtering, |this| {
                        this.child(
                            div()
                                .id("object-filter-clear")
                                .size(self.u(22.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(color(0xe3dfea)))
                                .text_size(self.u(14.))
                                .text_color(color(MUTED))
                                .child("×")
                                .on_click(on_click!(cx, |e| {
                                    e.object_filter.clear();
                                    e.filtering = false;
                                })),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|e, _ev: &MouseDownEvent, _, cx| {
                            e.filtering = !e.filtering;
                            if !e.filtering {
                                e.object_filter.clear();
                            }
                            e.editing = None;
                            e.rename = None;
                            cx.notify();
                        }),
                    ),
            );

        // Build one row per visible tree node.
        let mut list = div().w_full().flex().flex_col().gap(self.u(6.));
        for (id, depth) in tree.iter() {
            if let Some(it) = self.doc.items.iter().find(|i| i.id == *id) {
                list = list.child(self.object_tree_row(it, *depth, cx));
            }
        }

        // Fixed header + scrollable list. The scroll container must be a
        // direct child of the panel's column with `flex_1` + `min_h(0)`;
        // nesting it under an unbounded wrapper made the panel overflow
        // and clip instead of scrolling.
        div()
            .id("object-tree-panel")
            .w(px(self.left_w))
            .flex_none()
            .h_full()
            .rounded(self.u(30.))
            .bg(color(WHITE))
            .p(self.u(20.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(header.flex_none())
            .child(self.canvas_tree_row(cx))
            .child(
                div()
                    .id("object-tree-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .mt(self.u(12.))
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col()
                    .child(list)
                    .when(tree.is_empty(), |this| {
                        this.child(
                            div()
                                .w_full()
                                .py(self.u(28.))
                                .text_center()
                                .text_size(self.u(14.))
                                .text_color(color(MUTED))
                                .child(if filter.is_empty() {
                                    "No objects"
                                } else {
                                    "No matches"
                                }),
                        )
                    }),
            )
    }

    /// One row in the Godot-style object tree. Shows:
    ///   • indentation + tree branch lines based on `depth`
    ///   • expand/collapse triangle (groups only)
    ///   • kind icon
    ///   • display name (or inline rename field)
    ///   • lock indicator, visibility toggle, "more" handle
    fn object_tree_row(&self, it: &Item, depth: usize, cx: &Context<Self>) -> impl IntoElement {
        let id = it.id;
        let selected = self.selected == Some(id) || self.selected_set.iter().any(|s| *s == id);
        let is_renaming = self.rename.as_ref().map(|r| r.id == id).unwrap_or(false);
        let display = it.display_name();
        let kind_body = kind_icon(it.kind);
        let tint = if it.hidden {
            color(MUTED)
        } else {
            item_color(it, it.fill)
        };
        let is_group = it.kind == Kind::Group;
        let has_kids = is_group && self.has_children(id);
        let expanded = self.expanded.contains(&id);
        let indent_step = self.u(18.);

        // Expand/collapse triangle. Only shown for groups with children;
        // leaf nodes show a blank spacer of the same width so the icons
        // line up vertically (Godot's tree does the same).
        let expand = if has_kids {
            div()
                .id(("exp", id as usize))
                .size(self.u(22.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(color(CHIP)))
                .child(glyph(
                    if expanded {
                        ICON_TREE_EXPANDED
                    } else {
                        ICON_TREE_COLLAPSED
                    },
                    self.u(14.),
                    color(MUTED),
                ))
                .on_click(on_click!(cx, move |e| e.toggle_expand(id)))
        } else {
            div().id(("exp", id as usize)).size(self.u(22.))
        };

        // Tree branch lines: for each ancestor level, draw a thin
        // vertical line segment to the left of the row. This gives the
        // Godot-style "indent guide" look.
        let mut indent = div().flex().items_center();
        for _ in 0..depth {
            indent = indent.child(
                div()
                    .w(indent_step)
                    .h_full()
                    .border_l_2()
                    .border_color(color(0xe3dfea)),
            );
        }

        let visibility = div()
            .id(("leye", id as usize))
            .size(self.u(26.))
            .rounded(self.u(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(color(CHIP)))
            .child(glyph(
                if it.hidden { ICON_EYE_OFF } else { ICON_EYE },
                self.u(16.),
                if it.hidden { color(MUTED) } else { color(INK) },
            ))
            .on_click(on_click!(cx, move |e| e.toggle_hidden_id(id)));

        let lock_chip = if it.locked {
            div()
                .size(self.u(22.))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(ICON_LOCK, self.u(14.), color(MUTED)))
                .into_any_element()
        } else {
            div().size(self.u(22.)).into_any_element()
        };

        let more = div()
            .id(("lmore", id as usize))
            .size(self.u(26.))
            .rounded(self.u(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(color(CHIP)))
            .child(glyph(ICON_MORE, self.u(16.), color(MUTED)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |e, ev: &MouseDownEvent, _, cx| {
                    e.open_menu(ev.position, Some(id));
                    cx.notify();
                }),
            )
            .on_click(on_click!(cx, move |e| {
                let b = e.page_bounds.get();
                let p = point(b.origin.x + b.size.width - px(180.), b.origin.y + px(40.));
                e.open_menu(p, Some(id));
            }));

        let name_area: Div = if is_renaming {
            let buf = self
                .rename
                .as_ref()
                .map(|r| r.buf.clone())
                .unwrap_or_default();
            div()
                .flex_1()
                .min_w(px(0.))
                .px(self.u(8.))
                .h(self.u(28.))
                .rounded(self.u(8.))
                .bg(color(TEAL_SOFT))
                .flex()
                .items_center()
                .text_size(self.u(14.))
                .text_color(color(INK))
                .child(format!("{}\u{2502}", truncate_chars(&buf, 18)))
        } else {
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(self.u(14.))
                .text_color(if it.hidden { color(MUTED) } else { color(INK) })
                .child(truncate_chars(&display, 18))
        };

        // The kind icon for a group uses the folder glyph; everything
        // else uses kind_icon().
        let kind_glyph_body = if is_group { ICON_GROUP } else { kind_body };

        div()
            .id(("object", id as usize))
            .w_full()
            .h(self.u(36.))
            .px(self.u(8.))
            .rounded(self.u(10.))
            .flex()
            .items_center()
            .gap(self.u(4.))
            .cursor_pointer()
            .bg(if selected {
                color(TEAL_SOFT)
            } else {
                transparent_black()
            })
            .hover(move |s| {
                s.bg(if selected {
                    color(0xc9eeec)
                } else {
                    color(CHIP)
                })
            })
            .child(indent)
            .child(expand)
            .child(
                div()
                    .size(self.u(24.))
                    .rounded(self.u(6.))
                    .bg(color(CHIP))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph(kind_glyph_body, self.u(14.), tint)),
            )
            .child(name_area)
            .child(lock_chip)
            .child(visibility)
            .child(more)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |e, ev: &MouseDownEvent, _, cx| {
                    // Single click selects the node and opens its
                    // inspector. Double-click also selects — the user
                    // asked for double-click on an object to open
                    // the inspector properties. Rename is via F2 or
                    // the right-click context menu, not double-click,
                    // so we don't start rename here.
                    e.select_id(id);
                    let _ = ev; // suppress unused warning
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |e, ev: &MouseDownEvent, _, cx| {
                    e.select_id(id);
                    e.open_menu(ev.position, Some(id));
                    cx.notify();
                }),
            )
    }

    // ----- context menu (Godot-style right-click popup) -----

    /// Builds one row of the context menu. Uses `on_mouse_down` instead
    /// of `on_click` so the action fires on mouse-DOWN — before the
    /// root's `on_mouse_down` handler (which bubbles up and would
    /// dismiss the menu). The `menu_actioned` flag tells `pointer_down`
    /// that this click was already handled.
    fn menu_item(
        &self,
        id_str: &'static str,
        icon_body: &'static str,
        label: &'static str,
        target: Option<u32>,
        on: impl Fn(&mut Editor) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        with_tooltip(
            div()
                .id((id_str, label.as_ptr() as usize))
                .w_full()
                .h(self.u(36.))
                .px(self.u(14.))
                .flex()
                .items_center()
                .gap(self.u(12.))
                .cursor_pointer()
                .hover(|s| s.bg(color(TEAL_SOFT)))
                .child(glyph(icon_body, self.u(17.), color(INK)))
                .child(
                    div()
                        .flex_1()
                        .text_size(self.u(14.))
                        .text_color(color(INK))
                        .child(label),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |e, _ev: &MouseDownEvent, _, cx| {
                        // Re-select the menu's target so the action applies
                        // to the right element even if the user had a
                        // multi-select.
                        if let Some(id) = target {
                            e.selected = Some(id);
                            e.selected_set.clear();
                            e.selected_set.push(id);
                        }
                        on(e);
                        e.menu = None;
                        // Prevent the root's pointer_down from also processing
                        // this click (which would start a canvas drag).
                        e.menu_actioned = true;
                        cx.notify();
                    }),
                ),
            label,
        )
        .into_any_element()
    }

    fn context_menu_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let target = menu.target;
        let pos = menu.pos;

        // Build the menu items. If a target exists we show the full node
        // menu; otherwise we show a slim "Paste here / Select all" menu.
        let mut items: Vec<AnyElement> = Vec::new();

        if let Some(id) = target {
            let it = self.doc.items.iter().find(|i| i.id == id).cloned();
            if let Some(it) = &it {
                let kind = it.kind;
                let label = it.display_name();
                // Header row: kind icon + label.
                items.push(
                    div()
                        .w_full()
                        .px(self.u(14.))
                        .py(self.u(10.))
                        .flex()
                        .items_center()
                        .gap(self.u(10.))
                        .child(glyph(kind_icon(kind), self.u(18.), color(INK)))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(self.u(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(INK))
                                .child(label),
                        )
                        .into_any_element(),
                );
                // Separator under the header.
                items.push(
                    div()
                        .w_full()
                        .h(px(1.))
                        .my(self.u(4.))
                        .bg(color(0xe9e3f1))
                        .into_any_element(),
                );
            }

            items.push(self.menu_item(
                "cmi",
                ICON_DUPLICATE,
                "Duplicate",
                Some(id),
                |e| e.duplicate(),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_COPY,
                "Copy",
                Some(id),
                |e| {
                    e.clipboard = e.selected_item().cloned();
                },
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_PASTE,
                "Paste",
                Some(id),
                |e| {
                    if let Some(it) = e.clipboard.clone() {
                        e.paste_item(it);
                    }
                },
                cx,
            ));

            // Separator.
            items.push(
                div()
                    .w_full()
                    .h(px(1.))
                    .my(self.u(4.))
                    .bg(color(0xe9e3f1))
                    .into_any_element(),
            );

            items.push(self.menu_item(
                "cmi",
                ICON_TO_FRONT,
                "Bring to front",
                Some(id),
                |e| e.arrange(Some(true), None),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_FORWARD,
                "Bring forward",
                Some(id),
                |e| e.arrange(None, Some(true)),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_BACKWARD,
                "Send backward",
                Some(id),
                |e| e.arrange(None, Some(false)),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_TO_BACK,
                "Send to back",
                Some(id),
                |e| e.arrange(Some(false), None),
                cx,
            ));

            items.push(
                div()
                    .w_full()
                    .h(px(1.))
                    .my(self.u(4.))
                    .bg(color(0xe9e3f1))
                    .into_any_element(),
            );

            // Alignment options (flattened, no submenu).
            items.push(self.menu_item(
                "cmi",
                ICON_ALIGN_LEFT,
                "Align left",
                Some(id),
                |e| e.align(Align::Left),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_ALIGN_CENTER,
                "Align center",
                Some(id),
                |e| e.align(Align::Center),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_ALIGN_RIGHT,
                "Align right",
                Some(id),
                |e| e.align(Align::Right),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_ALIGN_TOP,
                "Align top",
                Some(id),
                |e| e.align(Align::Top),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_ALIGN_MIDDLE,
                "Align middle",
                Some(id),
                |e| e.align(Align::Middle),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_ALIGN_BOTTOM,
                "Align bottom",
                Some(id),
                |e| e.align(Align::Bottom),
                cx,
            ));

            items.push(
                div()
                    .w_full()
                    .h(px(1.))
                    .my(self.u(4.))
                    .bg(color(0xe9e3f1))
                    .into_any_element(),
            );

            let locked = self
                .doc
                .items
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.locked)
                .unwrap_or(false);
            let hidden = self
                .doc
                .items
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.hidden)
                .unwrap_or(false);
            items.push(self.menu_item(
                "cmi",
                if locked { ICON_UNLOCK } else { ICON_LOCK },
                if locked { "Unlock" } else { "Lock" },
                Some(id),
                |e| e.toggle_lock(),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                if hidden { ICON_EYE } else { ICON_EYE_OFF },
                if hidden { "Show" } else { "Hide" },
                Some(id),
                |e| e.toggle_hidden(),
                cx,
            ));
            items.push(self.menu_item(
                "cmi",
                ICON_DELETE,
                "Delete",
                Some(id),
                |e| e.delete_selected(),
                cx,
            ));

            // Group / Ungroup — only shown when there is something to
            // group (2+ selected) or the target is itself a group.
            let is_group = self
                .doc
                .items
                .iter()
                .find(|i| i.id == id)
                .map(|i| i.kind == Kind::Group)
                .unwrap_or(false);
            if is_group {
                items.push(
                    div()
                        .w_full()
                        .h(px(1.))
                        .my(self.u(4.))
                        .bg(color(0xe9e3f1))
                        .into_any_element(),
                );
                items.push(self.menu_item(
                    "cmi",
                    ICON_UNGROUP,
                    "Ungroup",
                    Some(id),
                    |e| e.ungroup_selected(),
                    cx,
                ));
            } else if self.selected_set.len() >= 2 {
                items.push(
                    div()
                        .w_full()
                        .h(px(1.))
                        .my(self.u(4.))
                        .bg(color(0xe9e3f1))
                        .into_any_element(),
                );
                items.push(self.menu_item(
                    "cmi",
                    ICON_GROUP,
                    "Group selection",
                    Some(id),
                    |e| e.group_selected(),
                    cx,
                ));
            }
        } else {
            // Empty-canvas menu: a slim "Paste here / Select all" variant.
            if self.clipboard.is_some() {
                items.push(self.menu_item(
                    "cmc",
                    ICON_PASTE,
                    "Paste here",
                    None,
                    |e| {
                        if let Some(it) = e.clipboard.clone() {
                            e.paste_item(it);
                        }
                    },
                    cx,
                ));
            }
            items.push(self.menu_item(
                "cmc",
                ICON_SCENE_TREE,
                "Select all",
                None,
                |e| {
                    e.selected_set = e.doc.items.iter().map(|i| i.id).collect();
                    e.selected = e.selected_set.last().copied();
                },
                cx,
            ));
            items.push(
                div()
                    .w_full()
                    .h(px(1.))
                    .my(self.u(4.))
                    .bg(color(0xe9e3f1))
                    .into_any_element(),
            );
            items.push(self.menu_item(
                "cmc",
                ICON_IMAGE,
                "Insert image…",
                None,
                |e| e.import_image(None),
                cx,
            ));
        }

        // The menu floats at the click position. It grows down-and-right;
        // if it would overflow the window the user can simply re-right-click
        // closer to the opposite edge. The menu is dismissed by Escape,
        // by clicking a menu item, or by right-clicking again.
        let menu_width = self.u(220.);
        let menu_x = px(f32::from(pos.x));
        let menu_y = px(f32::from(pos.y));

        let mut body = div()
            .w(menu_width)
            .rounded(self.u(14.))
            .bg(color(WHITE))
            .shadow_lg()
            .border_2()
            .border_color(color(0xe9e3f1))
            .p(self.u(6.))
            .flex()
            .flex_col()
            .gap(self.u(2.));
        // Note: we intentionally do NOT add on_mouse_down here to stop
        // propagation. The menu items use on_mouse_down (which fires
        // before the root's handler) and set the `menu_actioned` flag,
        // which is checked in pointer_down. This avoids relying on
        // stop_propagation, whose API availability varies across GPUI
        // versions.
        for it in items {
            body = body.child(it);
        }

        Some(
            div()
                .absolute()
                .left(menu_x)
                .top(menu_y)
                .child(body)
                .into_any_element(),
        )
    }

    // ----- canvas -----

    /// Renders a Kind::Image item: an overflow-hidden frame (for crop and
    /// corner rounding) containing the GPU texture at the crop-expanded
    /// size, offset so the visible region fills the item box.
    fn image_item_view(&self, it: &Item) -> AnyElement {
        let z = self.zoom;
        let asset = self.image_asset(it.image_id);
        let texture = asset.and_then(|a| a.texture.clone());
        let Some(texture) = texture else {
            // Placeholder while the asset is missing or still decoding.
            return div()
                .absolute()
                .left(px(it.x * z))
                .top(px(it.y * z))
                .w(px(it.w * z))
                .h(px(it.h * z))
                .bg(color(0xd9d2e8))
                .border_2()
                .border_color(color(MUTED))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(ICON_IMAGE, self.u(22.), color(MUTED)))
                .into_any_element();
        };
        let (cl, ct, cr, cb) = it.image_crop;
        let vw = (1. - cl - cr).max(0.01);
        let vh = (1. - ct - cb).max(0.01);
        let full_w = it.w / vw;
        let full_h = it.h / vh;
        let radius = it.radius as f32 / 100. * (it.w.min(it.h) * z / 2.).max(1.);
        // Soft shadow rings behind the image. They live outside the crop
        // frame (which clips its children) so the glow can extend past
        // the image bounds.
        let shadow_kids: Vec<AnyElement> = if it.shadow {
            let scol = color(it.shadow_color);
            let (sdx, sdy, sblur) = (
                it.shadow_dx as f32 * z,
                it.shadow_dy as f32 * z,
                it.shadow_blur as f32 * z,
            );
            (0..5)
                .map(|i| {
                    let t = i as f32 / 4.;
                    let e = sblur * 0.45 * (1. - t);
                    let alpha = 0.27 * (1. - t) * (1. - t);
                    div()
                        .absolute()
                        .left(px(sdx - e))
                        .top(px(sdy - e))
                        .w(px(it.w * z + 2. * e))
                        .h(px(it.h * z + 2. * e))
                        .rounded(px(radius + e))
                        .bg(scol.opacity(alpha))
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };
        // The crop frame: clips the (oversized) texture to the item box.
        let frame = div()
            .absolute()
            .left(px(0.))
            .top(px(0.))
            .w(px(it.w * z))
            .h(px(it.h * z))
            .overflow_hidden()
            .when(it.radius > 0, |d| d.rounded(px(radius)))
            .child(
                img(ImageSource::Render(texture))
                    .object_fit(ObjectFit::Fill)
                    .absolute()
                    .left(px(-(cl * full_w) * z))
                    .top(px(-(ct * full_h) * z))
                    .w(px(full_w * z))
                    .h(px(full_h * z)),
            );
        div()
            .absolute()
            .left(px(it.x * z))
            .top(px(it.y * z))
            .w(px(it.w * z))
            .h(px(it.h * z))
            .opacity((it.opacity as f32 / 100.).clamp(0., 1.))
            .children(shadow_kids)
            .child(frame)
            .into_any_element()
    }

    fn item_view(&self, it: &Item) -> AnyElement {
        let z = self.zoom;
        // Groups have no visual representation on the canvas — they are
        // purely organisational nodes in the scene tree.
        if it.kind == Kind::Group {
            return div().absolute().size(px(0.)).into_any_element();
        }
        // The item being edited is rendered by the embedded TextEditor
        // (with real caret, selection highlight and glyph-accurate
        // wrapping), not by this plain view.
        if self.text_editor.is_some() && self.editing == Some(it.id) {
            return div().absolute().size(px(0.)).into_any_element();
        }
        if it.kind == Kind::Image {
            return self.image_item_view(it);
        }
        if it.kind == Kind::Text {
            // Rich text rendered with the exact same shaping, wrapping and
            // alignment as the editing view (style spans included), so the
            // canvas never "jumps" when a text item enters or leaves edit
            // mode.
            let mut style = text_editor::TextStyleSpec::new(
                it.font_family.clone(),
                px(it.font as f32 * z),
                item_color(&it, it.fill),
            );
            style.bold = it.bold;
            style.italic = it.italic;
            style.underline = it.underline;
            style.strikethrough = it.strikethrough;
            style.line_height = it.line_height;
            style.align = match it.align {
                TextAlign::Left => text_editor::TextAlign::Left,
                TextAlign::Center => text_editor::TextAlign::Center,
                TextAlign::Right => text_editor::TextAlign::Right,
            };
            let spans: Vec<text_editor::Span> = it
                .text_spans
                .iter()
                .map(|s| text_editor::Span {
                    start: s.start,
                    end: s.end,
                    flags: text_editor::StyleFlags {
                        bold: s.bold,
                        italic: s.italic,
                        underline: s.underline,
                        strikethrough: s.strikethrough,
                        color: s.color,
                    },
                })
                .collect();
            let runs = text_editor::build_rich_runs(it.text.len(), &style, &spans, None);
            let metrics = self
                .runtime
                .text_metrics(it.w, z, it.h, it.text.lines().count().max(1));
            let _line_count = metrics.line_count;
            return div()
                .absolute()
                .left(px(it.x * z))
                .top(px(it.y * z))
                .w(px(it.w * z))
                .h(px(metrics.height * z))
                .opacity((it.opacity as f32 / 100.).clamp(0., 1.))
                .child(text_editor::rich_text_display(it.text.clone(), style, runs))
                .into_any_element();
        }
        let pts = world_points(it);
        let (x0, y0, x1, y1) = bounds_of(&pts);
        let pad = it.line_w as f32 / 2. + 3.;
        let (ox, oy) = (x0 - pad, y0 - pad);
        let local: Vec<P> = pts
            .iter()
            .map(|p| ((p.0 - ox) * z, (p.1 - oy) * z))
            .collect();
        let open = item_is_open(it);
        let _triangles_ready = self.runtime.tessellation(it.id).is_some();
        let main = item_color(it, it.fill);
        let outline = if it.line_w > 0 {
            Some((item_color(it, it.outline), it.line_w as f32 * z))
        } else {
            None
        };
        let (fill_c, stroke_c) = if open {
            (None, Some((main, it.line_w.max(1) as f32 * z)))
        } else {
            (Some(main), outline)
        };
        let gradient = it.gradient && !open;
        let grad_kind = it.gradient_kind;
        let grad_angle = it.gradient_angle;
        let grad_from = main;
        // In fade mode the end stop is the same colour with alpha 0, so
        // `mix_alpha` blends toward transparency (aurora glows).
        let grad_to = if it.gradient_fade {
            item_color(it, it.gradient_to).opacity(0.)
        } else {
            item_color(it, it.gradient_to)
        };
        let shadow: Option<ShadowSpec> = it.shadow.then(|| ShadowSpec {
            color: color(it.shadow_color).opacity(0.85),
            dx: it.shadow_dx as f32 * z,
            dy: it.shadow_dy as f32 * z,
            blur: it.shadow_blur as f32 * z,
        });
        let shadow_stroke = it.line_w.max(1) as f32 * z;
        canvas(
            |_, _, _| (),
            move |b, _, window, _| {
                let origin = (f32::from(b.origin.x), f32::from(b.origin.y));
                if let Some(sh) = shadow {
                    paint_shadow_poly(window, origin, &local, !open, shadow_stroke, sh);
                }
                if gradient {
                    paint_gradient_poly(
                        window, origin, &local, grad_kind, grad_angle, grad_from, grad_to,
                    );
                    if let Some((stroke, width)) = stroke_c {
                        paint_poly(window, origin, &local, true, None, Some((stroke, width)));
                    }
                } else {
                    paint_poly(window, origin, &local, !open, fill_c, stroke_c);
                }
            },
        )
        .absolute()
        .left(px(ox * z))
        .top(px(oy * z))
        .w(px((x1 - x0 + 2. * pad) * z))
        .h(px((y1 - y0 + 2. * pad) * z))
        .into_any_element()
    }

    fn viewport_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let z = self.zoom;
        let (pw, ph) = (self.doc.page_w, self.doc.page_h);
        let vp_cell = self.viewport.clone();
        let page_cell = self.page_bounds.clone();
        let overlay_cell = self.page_bounds.clone();
        let sel = self.selected_item().cloned();
        // Secondary selections = everyone in `selected_set` except the
        // primary `selected`. Their bounding boxes are drawn without
        // handles so the user can see the whole multi-select.
        let secondary: Vec<Item> = self
            .selected_set
            .iter()
            .filter(|id| Some(**id) != self.selected)
            .filter_map(|id| self.doc.items.iter().find(|i| i.id == *id).cloned())
            .collect();
        let show_handles =
            !matches!(self.tool, Tool::Draw | Tool::Pen | Tool::Hand) && self.editing.is_none();
        let guides: Vec<Guide> = self
            .guides
            .iter()
            .map(|g| Guide {
                vertical: g.vertical,
                pos: g.pos,
            })
            .collect();
        let draft = if self.tool == Tool::Pen {
            pen_curve(&self.pen_points)
        } else {
            self.draft.clone()
        };
        let pen_points = self.pen_points.clone();
        let show_grid = self.show_grid;
        let canvas_tool = self.tool == Tool::Canvas;
        let draft_style = (color(self.color), self.brush as f32 * z);
        // Active marquee rectangle (in page coords) if a marquee drag is
        // in progress.
        let marquee = match &self.drag {
            Drag::Marquee { start, current } => Some((*start, *current)),
            _ => None,
        };
        let region = self.export_region;
        let handle_dragging = matches!(self.drag, Drag::Resize { .. } | Drag::Rotate { .. });
        let page_rect = self.page_bounds.get();
        let viewport_rect = self.viewport.get();
        let handle_offset = (
            f32::from(page_rect.origin.x - viewport_rect.origin.x),
            f32::from(page_rect.origin.y - viewport_rect.origin.y),
        );
        // Crosshair is the native GPUI equivalent of a plus/drawing cursor.
        // When the Pen is over its first anchor, use a pointing hand to show
        // that the next click will close the path.
        let pen_close_target = self.tool == Tool::Pen
            && self.pen_points.len() >= 2
            && self.pointer_page.map_or(false, |p| self.pen_near_start(p));
        let canvas_cursor = match self.tool {
            Tool::Pen if pen_close_target => CursorStyle::PointingHand,
            Tool::Shapes | Tool::Draw | Tool::Pen => CursorStyle::Crosshair,
            Tool::Hand => CursorStyle::OpenHand,
            _ => CursorStyle::Arrow,
        };
        let cursor_handles: Vec<AnyElement> = if show_handles {
            sel.as_ref()
                .map(|item| {
                    let item_id = item.id;
                    handle_points(item, z)
                        .into_iter()
                        .enumerate()
                        .map(|(index, (handle, (x, y)))| {
                            let cursor = if handle_dragging {
                                CursorStyle::ClosedHand
                            } else {
                                match handle {
                                    // GPUI has no platform-independent
                                    // circular-arrow cursor; OpenHand is its
                                    // native transform/grab cursor.
                                    Handle::Rotate => CursorStyle::OpenHand,
                                    Handle::Size(0, _) => CursorStyle::ResizeUpDown,
                                    Handle::Size(_, 0) => CursorStyle::ResizeLeftRight,
                                    Handle::Size(sx, sy) if sx == sy => {
                                        CursorStyle::ResizeUpRightDownLeft
                                    }
                                    Handle::Size(_, _) => CursorStyle::ResizeUpLeftDownRight,
                                }
                            };
                            div()
                                .id(("shape-handle-cursor", index))
                                .absolute()
                                .left(px(handle_offset.0 + x * z - 10.))
                                .top(px(handle_offset.1 + y * z - 10.))
                                .size(px(20.))
                                .cursor(cursor)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                        let Some(item) = this
                                            .doc
                                            .items
                                            .iter()
                                            .find(|item| item.id == item_id)
                                            .cloned()
                                        else {
                                            return;
                                        };
                                        if item.locked {
                                            return;
                                        }
                                        this.drag = match handle {
                                            Handle::Rotate => Drag::Rotate { id: item_id },
                                            Handle::Size(sx, sy) => Drag::Resize {
                                                id: item_id,
                                                handle: (sx, sy),
                                                start: item,
                                            },
                                        };
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                )
                                .into_any_element()
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let canvas_handles: Vec<AnyElement> = if self.tool == Tool::Canvas {
            [
                ((1, 0), pw, ph / 2., CursorStyle::ResizeLeftRight),
                ((0, 1), pw / 2., ph, CursorStyle::ResizeUpDown),
                ((1, 1), pw, ph, CursorStyle::ResizeUpLeftDownRight),
            ]
            .into_iter()
            .enumerate()
            .map(|(index, (handle, x, y, cursor))| {
                div()
                    .id(("canvas-resize-handle", index))
                    .absolute()
                    .left(px(handle_offset.0 + x * z - 11.))
                    .top(px(handle_offset.1 + y * z - 11.))
                    .size(px(22.))
                    .cursor(cursor)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.commit_canvas_dimension_edit();
                            this.drag = Drag::CanvasResize {
                                handle,
                                start: ev.position,
                                start_w: this.doc.page_w,
                                start_h: this.doc.page_h,
                                start_pan: this.pan,
                            };
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .into_any_element()
            })
            .collect()
        } else {
            Vec::new()
        };

        let page = div()
            .relative()
            .flex_none()
            .w(px(pw * z))
            .h(px(ph * z))
            .left(px(self.pan.0))
            .top(px(self.pan.1))
            .bg(color(self.doc.bg))
            .shadow_lg()
            .overflow_hidden()
            .child(
                canvas(move |b, _, _| page_cell.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .when(show_grid, |page| {
                page.child(
                    canvas(
                        move |_, _, _| (),
                        move |b, _, window, _| {
                            let origin = (f32::from(b.origin.x), f32::from(b.origin.y));
                            paint_grid(window, origin, z, (pw, ph));
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .children(
                self.doc
                    .items
                    .iter()
                    .filter(|it| !it.hidden && it.kind != Kind::Group)
                    .map(|it| self.item_view(it)),
            )
            // The embedded Zed-style TextEditor renders the text item
            // being edited, positioned exactly where the item sits on
            // the page. It handles its own focus, caret, selection and
            // IME input.
            .when_some(
                match (self.text_editor.clone(), self.editing) {
                    (Some(editor), Some(id)) => self
                        .doc
                        .items
                        .iter()
                        .find(|i| i.id == id)
                        .map(|it| (editor, it.x, it.y, it.w)),
                    _ => None,
                },
                |page, (editor, x, y, w)| {
                    page.child(
                        div()
                            .absolute()
                            .left(px(x * z))
                            .top(px(y * z))
                            .w(px(w * z))
                            .child(editor),
                    )
                },
            );

        div()
            .id("viewport")
            .relative()
            .flex_1()
            .flex_shrink_1()
            .h_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .overflow_hidden()
            .rounded(self.u(28.))
            .bg(color(STAGE))
            .cursor(canvas_cursor)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let drop_at = this.to_page(window.mouse_position());
                for (index, path) in paths.paths().iter().enumerate() {
                    let offset = index as f32 * 24.;
                    this.import_image_path(path, Some((drop_at.0 + offset, drop_at.1 + offset)));
                }
                cx.notify();
            }))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|e, ev: &MouseDownEvent, window, cx| {
                    e.pointer_down(ev, window, cx);
                    cx.notify();
                }),
            )
            // Right-click opens the context menu (Godot-style).
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|e, ev: &MouseDownEvent, _, cx| {
                    let p = e.to_page(ev.position);
                    let target = e.pick(p);
                    e.open_menu(ev.position, target);
                    cx.notify();
                }),
            )
            .child(
                canvas(move |b, _, _| vp_cell.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(page)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let b = overlay_cell.get();
                        let origin = (f32::from(b.origin.x), f32::from(b.origin.y));
                        paint_overlay(
                            window,
                            origin,
                            z,
                            sel.as_ref(),
                            &secondary,
                            show_handles,
                            canvas_tool,
                            &guides,
                            (pw, ph),
                            &draft,
                            &pen_points,
                            draft_style,
                            marquee,
                            region,
                        );
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(cursor_handles)
            .children(canvas_handles)
    }

    // ----- chrome -----

    fn round_button(&self, id: &'static str, body: &'static str, enabled: bool) -> Stateful<Div> {
        let button = div()
            .id(id)
            .size(self.u(50.))
            .rounded_full()
            .bg(color(WHITE))
            .flex()
            .items_center()
            .justify_center()
            .when(enabled, |this| {
                this.cursor_pointer().hover(|s| s.bg(color(0xf6f3fa)))
            })
            .when(!enabled, |this| this.opacity(0.45))
            .child(glyph(body, self.u(23.), color(INK)));
        with_tooltip(
            button,
            match id {
                "undo" => "Undo · Ctrl/Cmd+Z",
                "redo" => "Redo · Ctrl/Cmd+Shift+Z",
                _ => "History",
            },
        )
    }

    fn tab_bar(&self, cx: &Context<Self>) -> Div {
        let mut tabs = div()
            .flex()
            .items_center()
            .gap(self.u(6.))
            .flex_1()
            .min_w(px(0.));
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = index == self.active_tab;
            let title = truncate_chars(&tab.project_name, 22);
            let close = with_tooltip(
                div()
                    .id(("tab-close", index))
                    .size(self.u(22.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(color(0xe3dfea)))
                    .text_size(self.u(15.))
                    .text_color(color(MUTED))
                    .child("×")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |e, _: &MouseDownEvent, _, cx| {
                            e.close_tab(index);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
                "Close tab",
            );
            tabs = tabs.child(
                div()
                    .id(("tab", index))
                    .h(self.u(34.))
                    .max_w(self.u(220.))
                    .px(self.u(12.))
                    .rounded(self.u(10.))
                    .flex()
                    .items_center()
                    .gap(self.u(6.))
                    .cursor_pointer()
                    .bg(if active { color(WHITE) } else { color(CHIP) })
                    .text_color(color(INK))
                    .hover(|s| s.bg(color(WHITE)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(self.u(13.))
                            .child(title),
                    )
                    .child(close)
                    .on_click(on_click!(cx, move |e| e.switch_tab(index))),
            );
        }
        div()
            .w_full()
            .h(self.u(38.))
            .flex()
            .items_center()
            .gap(self.u(8.))
            .child(tabs)
            .child(
                self.button(("tab-open", 0), "+", false)
                    .on_click(on_click!(cx, |e| e.open_project())),
            )
    }

    fn top_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let notice = self.notice.clone();
        let (name, editing) = (self.project_name.clone(), self.name_editing);
        let title = if editing {
            format!("{}▏", self.name_buf)
        } else {
            name
        };
        div()
            .w_full()
            .h(self.u(52.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(self.u(12.))
                    .child(
                        self.round_button("undo", ICON_UNDO, self.cursor > 0)
                            .on_click(on_click!(cx, |e| e.undo())),
                    )
                    .child(
                        self.round_button("redo", ICON_REDO, self.cursor + 1 < self.steps.len())
                            .on_click(on_click!(cx, |e| e.redo())),
                    )
                    .child(
                        div()
                            .id("project-name")
                            .ml(self.u(4.))
                            .px(self.u(12.))
                            .py(self.u(6.))
                            .rounded(self.u(10.))
                            .text_size(self.u(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if editing {
                                color(TEAL_DARK)
                            } else {
                                color(INK)
                            })
                            .when(editing, |d| {
                                d.bg(color(TEAL_SOFT)).border_2().border_color(color(TEAL))
                            })
                            .when(!editing, |d| {
                                d.cursor_pointer().hover(|s| s.bg(color(0xf1eef7)))
                            })
                            .child(title)
                            .on_click(on_click!(cx, |e| e.begin_name_edit())),
                    )
                    .children(notice.map(|n| {
                        div()
                            .text_size(self.u(14.))
                            .text_color(color(TEAL_DARK))
                            .child(n)
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(self.u(10.))
                    .child(
                        self.pill_button("open-btn", ICON_OPEN, "Open")
                            .on_click(on_click!(cx, |e| e.open_project())),
                    )
                    .child(
                        self.pill_button("save-btn", ICON_SAVE, "Save")
                            .on_click(on_click!(cx, |e| e.save_project())),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("export")
                                    .px(self.u(30.))
                                    .h(self.u(50.))
                                    .rounded_full()
                                    .bg(color(INK))
                                    .flex()
                                    .items_center()
                                    .gap(self.u(8.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color(0x49345f)))
                                    .text_size(self.u(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(WHITE))
                                    .tooltip(|window, cx| Tooltip::new("Export").build(window, cx))
                                    .child("Export")
                                    .child(glyph(ICON_CHEVRON, self.u(16.), color(WHITE)))
                                    .on_click(on_click!(cx, |e| {
                                        e.export_menu_open = !e.export_menu_open
                                    })),
                            )
                            .when(self.export_menu_open, |wrap| {
                                wrap.child(
                                    deferred(
                                        div()
                                            .absolute()
                                            .top(self.u(58.))
                                            .right(px(0.))
                                            .w(self.u(250.))
                                            .rounded(self.u(14.))
                                            .bg(color(WHITE))
                                            .shadow_lg()
                                            .border_2()
                                            .border_color(color(0xe9e3f1))
                                            .p(self.u(6.))
                                            .flex()
                                            .flex_col()
                                            .gap(self.u(2.))
                                            .child(self.export_menu_item(
                                                0,
                                                "PNG",
                                                ExportFormat::Png,
                                                cx,
                                            ))
                                            .child(self.export_menu_item(
                                                1,
                                                "JPG",
                                                ExportFormat::Jpg,
                                                cx,
                                            ))
                                            .child(self.export_menu_item(
                                                2,
                                                "SVG",
                                                ExportFormat::Svg,
                                                cx,
                                            )),
                                    )
                                    .with_priority(100),
                                )
                            }),
                    ),
            )
    }

    /// One row of the Export dropdown.
    fn export_menu_item(
        &self,
        idx: usize,
        title: &'static str,
        fmt: ExportFormat,
        cx: &Context<Self>,
    ) -> AnyElement {
        with_tooltip(
            div()
                .id(("export-item", idx))
                .w_full()
                .h(self.u(42.))
                .px(self.u(12.))
                .flex()
                .items_center()
                .gap(self.u(10.))
                .cursor_pointer()
                .hover(|s| s.bg(color(TEAL_SOFT)))
                .child(glyph(ICON_DOWNLOAD, self.u(18.), color(INK)))
                .child(
                    div()
                        .text_size(self.u(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(INK))
                        .child(title),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |e, _: &MouseDownEvent, _, cx| {
                        e.export_menu_open = false;
                        e.do_export_scoped(fmt, ExportScope::Page);
                        cx.notify();
                    }),
                ),
            format!("Export {title}"),
        )
        .into_any_element()
    }

    /// Outline pill button used for Save / Open next to Export.
    fn pill_button(
        &self,
        id: &'static str,
        icon: &'static str,
        label: &'static str,
    ) -> Stateful<Div> {
        let button = div()
            .id(id)
            .px(self.u(20.))
            .h(self.u(50.))
            .rounded_full()
            .bg(color(WHITE))
            .border_2()
            .border_color(color(0xd8d3e0))
            .flex()
            .items_center()
            .gap(self.u(8.))
            .cursor_pointer()
            .hover(|s| s.bg(color(0xf6f3fa)))
            .text_size(self.u(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color(INK))
            .child(glyph(icon, self.u(18.), color(INK)))
            .child(label);
        with_tooltip(
            button,
            match label {
                "Open" => "Open project · Ctrl/Cmd+O",
                "Save" => "Save project · Ctrl/Cmd+S",
                _ => label,
            },
        )
    }

    fn tool_button(&self, index: usize, tool: Tool, cx: &Context<Self>) -> impl IntoElement {
        let active = self.tool == tool;
        let tint = if active { color(INK) } else { color(WHITE) };
        let content: AnyElement = if tool == Tool::Text {
            div()
                .text_size(self.u(23.))
                .font_weight(FontWeight::BOLD)
                .text_color(tint)
                .child("Aa")
                .into_any_element()
        } else {
            glyph(tool.icon(), self.u(26.), tint).into_any_element()
        };
        let button = div()
            .id(("tool", index))
            .size(self.u(60.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if active {
                color(GOLD)
            } else {
                transparent_black()
            })
            .when(!active, |this| this.hover(|s| s.bg(color(0x3f2d57))))
            .child(content)
            .on_click(on_click!(cx, |e| e.set_tool(tool)));
        let (name, shortcut) = match tool {
            Tool::Select => ("Select", "V"),
            Tool::Shapes => ("Shapes", "R"),
            Tool::Text => ("Text", "T"),
            Tool::Draw => ("Draw", "P"),
            Tool::Pen => ("Pen", "B"),
            Tool::Hand => ("Hand", "H"),
            Tool::Tune => ("Tune", ""),
            Tool::Canvas => ("Canvas", "C"),
        };
        with_tooltip(
            button,
            if shortcut.is_empty() {
                name.to_string()
            } else {
                format!("{name} · {shortcut}")
            },
        )
    }

    fn bottom_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        // The bottom bar now holds only the centered tool dock and the
        // zoom cluster on the right. The Trail control that used to live
        // on the left has been removed; the object tree on the left
        // edge of the canvas now plays the "where are my objects" role,
        // which is the Godot scene-tree model the user asked for.
        div()
            .w_full()
            .h(self.u(80.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            // Left side: a small status line (current tool + selection
            // count) so the bar isn't visually unbalanced.
            .child(
                div()
                    .w(self.u(250.))
                    .px(self.u(8.))
                    .flex()
                    .items_center()
                    .gap(self.u(10.))
                    .text_size(self.u(14.))
                    .text_color(color(MUTED))
                    .child(glyph(ICON_SCENE_TREE, self.u(20.), color(MUTED)))
                    .child({
                        let n = self.doc.items.len();
                        let sel = self.selected_set.len().max(if self.selected.is_some() {
                            1
                        } else {
                            0
                        });
                        if n == 0 {
                            "No objects".to_string()
                        } else if sel > 1 {
                            format!("{n} objects · {sel} selected")
                        } else if sel == 1 {
                            format!("{n} objects · 1 selected")
                        } else {
                            format!("{n} objects")
                        }
                    }),
            )
            .child(
                div()
                    .h(self.u(80.))
                    .px(self.u(26.))
                    .gap(self.u(10.))
                    .rounded_full()
                    .bg(color(INK))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(
                        Tool::ALL
                            .iter()
                            .enumerate()
                            .map(|(i, tool)| self.tool_button(i, *tool, cx)),
                    ),
            )
            .child(
                div()
                    .w(self.u(250.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(self.u(8.))
                    .child(
                        self.button(("view", 0), "Grid", self.show_grid)
                            .on_click(on_click!(cx, |e| e.toggle_grid())),
                    )
                    .child(
                        self.button(("zoom", 0), "-", false)
                            .on_click(on_click!(cx, |e| e.zoom_by(1. / 1.2))),
                    )
                    .child(
                        div()
                            .w(self.u(52.))
                            .text_center()
                            .text_size(self.u(14.))
                            .text_color(color(MUTED))
                            .child(format!("{}%", (self.zoom * 100.).round() as i32)),
                    )
                    .child(
                        self.button(("zoom", 1), "+", false)
                            .on_click(on_click!(cx, |e| e.zoom_by(1.2))),
                    )
                    .child(
                        self.button(("zoom", 2), "Fit", self.fit)
                            .on_click(on_click!(cx, |e| e.zoom_fit())),
                    ),
            )
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.runtime.begin_frame();
        debug_assert_eq!(self.runtime.current_tool(), perf_tool(self.tool));
        let _ = self.runtime.history_lengths();
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let vs = window.viewport_size();
        self.scale = (f32::from(vs.width) / 1440.)
            .min(f32::from(vs.height) / 900.)
            .clamp(0.7, 1.35);

        let vp = self.viewport.get();
        let (vw, vh) = (f32::from(vp.size.width), f32::from(vp.size.height));
        let viewport_changed = (vw, vh) != self.vp_seen;
        if viewport_changed {
            self.vp_seen = (vw, vh);
            window.refresh();
        }
        // Fit is a request, not a per-frame reset. Recomputing it on every
        // notification made an ordinary canvas click restore zoom and pan.
        // Refit only when the viewport changes or an action explicitly
        // requests fitting.
        if self.fit && (viewport_changed || self.vp_seen == (-1., -1.)) && vw > 10. && vh > 10. {
            let inset = 48.;
            self.zoom = ((vw - inset) / self.doc.page_w)
                .min((vh - inset) / self.doc.page_h)
                .clamp(0.05, 8.);
            self.pan = (0., 0.);
        }

        // Ensure the ColorPickerState entities and font cache exist.
        self.ensure_color_states(window, cx);
        self.load_fonts_if_needed(window, cx);

        // Push typography changes (from slider drags) into the embedded
        // TextEditor so the live edit view restyles immediately.
        if self.editor_style_dirty && self.text_editor.is_some() {
            self.editor_style_dirty = false;
            self.sync_editor_style(cx);
        }

        // Refocus the embedded text editor after toolbar interactions
        // (B/I/U/S, colour) so typing continues without re-clicking.
        if self.refocus_editor {
            self.refocus_editor = false;
            if let Some(ed) = self.text_editor.clone() {
                ed.update(cx, |te, cx| te.focus(window, cx));
            }
        }

        // A freshly-added text item begins its editing session here,
        // where a Window is available for the editor entity.
        if let Some(id) = self.pending_edit.take() {
            if self.doc.items.iter().any(|i| i.id == id) && self.editing.is_none() {
                self.start_edit(id, true, window, cx);
            }
        }

        div()
            .id("root")
            .size_full()
            .bg(color(BG))
            .text_color(color(INK))
            .px(self.u(44.))
            .pt(self.u(30.))
            .pb(self.u(26.))
            .flex()
            .flex_col()
            .gap(self.u(18.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|e, ev: &KeyDownEvent, _, cx| {
                e.key_down(ev);
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|e, ev: &MouseMoveEvent, _, cx| {
                if e.text_selecting {
                    e.update_text_selection(ev);
                    cx.notify();
                } else {
                    e.pointer_moved(ev);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|e, _: &MouseUpEvent, _, cx| {
                    e.pointer_released();
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|e, _: &MouseUpEvent, _, cx| {
                    e.pointer_released();
                    cx.notify();
                }),
            )
            .child(self.tab_bar(cx))
            .child(self.top_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .flex()
                    .gap(self.u(10.))
                    // Left: scene tree (Godot-style hierarchy).
                    // Splitters: drag to resize either docked panel.
                    // Middle: canvas viewport.
                    // Right: inspector (properties / text editor).
                    .child(self.object_tree_panel(cx))
                    .child(self.panel_splitter(PanelSide::Left, cx))
                    .child(self.viewport_view(cx))
                    .child(self.panel_splitter(PanelSide::Right, cx))
                    .child(self.side_panel(cx)),
            )
            .child(self.bottom_bar(cx))
            // The context menu floats over everything when open. It is
            // added last so it paints on top.
            .when_some(self.context_menu_view(cx), |this, menu| this.child(menu))
    }
}

pub(crate) fn run() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        text_editor::init(cx);
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Editor::new(cx)),
        )
        .detach_and_log_err(cx);
    });
}
