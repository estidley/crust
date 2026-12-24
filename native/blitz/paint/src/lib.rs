//! Paint a [`blitz_dom::BaseDocument`] by pushing [`anyrender`] drawing commands into
//! an impl [`anyrender::PaintScene`].

#![allow(clippy::collapsible_if)]

mod blend;
mod color;
mod debug_overlay;
mod filters;
mod gradient;
mod kurbo_css;
mod layers;
mod motion;
mod render;
mod sizing;
mod text;
mod text_decorations;

use std::collections::HashMap;

use anyrender::recording::RenderCommand;
use anyrender::{PaintScene, Scene};
use blitz_dom::{BaseDocument, NodeId, util::Color};
use render::BlitzDomPainter;

const FONT_EMBOLDEN_ENABLED: bool = cfg!(any(
    feature = "font-embolden",
    all(feature = "apple-font-embolden", target_os = "macos"),
    all(feature = "apple-font-embolden", target_os = "ios"),
));

fn is_light(text: Color) -> bool {
    let [red, green, blue, _] = text.components;
    0.3 * red + 0.6 * green + 0.1 * blue > 0.6
}

/// The color behind text that somebody looked for. The one they look at now stands out.
fn found_color(text: Color, is_now: bool) -> Color {
    match (is_light(text), is_now) {
        (false, false) => Color::from_rgb8(255, 236, 80),
        (false, true) => Color::from_rgb8(255, 150, 50),
        (true, false) => Color::from_rgb8(112, 92, 0),
        (true, true) => Color::from_rgb8(178, 84, 0),
    }
}

/// The color behind selected text, on which text of the given color can still be read.
fn selection_color(text: Color) -> Color {
    if is_light(text) {
        Color::from_rgb8(0, 95, 184)
    } else {
        Color::from_rgb8(180, 213, 255)
    }
}

/// Pre-computed `Scene`s for each CustomWidget, keyed by `(document id, node id)`
type CustomWidgetSceneMap = HashMap<(usize, NodeId), Scene>;

/// Paint a [`blitz_dom::BaseDocument`] by pushing drawing commands into
/// an impl [`anyrender::PaintScene`].
///
/// This function assumes that the styles and layout in the [`BaseDocument`] are already
/// resolved. Please ensure that this is the case before trying to paint.
///
/// The implementation of [`PaintScene`] is responsible for handling the commands that are pushed into it.
/// Generally this will involve executing them to draw a rasterized image/texture. But in some cases it may choose to
/// transform them to a vector format (e.g. SVG/PDF) or serialize them in raw form for later use.
/// `visual_zoom` is an optional visual zoom factor applied on top of the document's layout scale
/// (`doc.viewport().scale_f64()`). Pass `1.0` to paint at the layout scale without an extra
/// transform, or another positive value to zoom without re-running layout.
pub fn paint_scene(
    scene: &mut impl PaintScene,
    doc: &mut BaseDocument,
    visual_zoom: f64,
    width: u32,
    height: u32,
    x_offset: u32,
    y_offset: u32,
) {
    if visual_zoom <= 0.0 || !visual_zoom.is_finite() {
        return;
    }

    // Run `.paint()` on every custom widget in the document (and all subdocuments) ahead of time.
    // This helps us avoid borrow-checker issues as we recurse down the tree (`.paint()` require `&mut self`).
    //
    // TODO: Take widget and sub-document visibility into account
    #[allow(unused_mut)]
    let mut custom_widget_scenes: CustomWidgetSceneMap = HashMap::new();
    #[cfg(feature = "custom-widget")]
    build_custom_widget_scenes(&mut custom_widget_scenes, doc, scene);

    let generator = BlitzDomPainter::new(
        doc,
        visual_zoom,
        width,
        height,
        x_offset as f64,
        y_offset as f64,
        &custom_widget_scenes,
    );
    generator.paint_scene(scene);
    blitz_dom::node::frame_painted();

    // println!(
    //     "Rendered using {} clips (depth: {}) (wanted: {})",
    //     CLIPS_USED.load(atomic::Ordering::SeqCst),
    //     CLIP_DEPTH_USED.load(atomic::Ordering::SeqCst),
    //     CLIPS_WANTED.load(atomic::Ordering::SeqCst)
    // );
}

#[cfg(feature = "custom-widget")]
fn build_custom_widget_scenes(
    custom_widget_scenes: &mut CustomWidgetSceneMap,
    doc: &mut BaseDocument,
    render_ctx: &mut impl anyrender::RenderContext,
) {
    let doc_id = doc.id();
    let scale = doc.viewport().scale_f64();

    // Process scenes for every custom widget in the document
    let custom_widget_node_ids = doc.custom_widget_node_ids();
    for node_id in custom_widget_node_ids.into_iter() {
        if let Some(scene) = process_custom_widget_node(doc, render_ctx, node_id, scale) {
            custom_widget_scenes.insert((doc_id, node_id), scene);
        }
    }

    // Recurse into sub documents
    let sub_document_node_ids = doc.sub_document_node_ids();
    for node_id in sub_document_node_ids.into_iter() {
        if let Some(sub_doc) = doc.get_node_to_paint(node_id).and_then(|node| node.subdoc_mut()) {
            let mut inner = sub_doc.inner_mut();
            build_custom_widget_scenes(custom_widget_scenes, &mut inner, render_ctx);
        }
    }
}

#[cfg(feature = "custom-widget")]
fn process_custom_widget_node(
    doc: &mut BaseDocument,
    render_ctx: &mut impl anyrender::RenderContext,
    node_id: NodeId,
    scale: f64,
) -> Option<Scene> {
    use blitz_dom::node::{CustomWidgetStatus, ProxyRenderContext};

    let node = doc.get_node_to_paint(node_id)?;
    let width = (node.final_layout().size.width as f64 * scale) as u32;
    let height = (node.final_layout().size.height as f64 * scale) as u32;

    if width == 0 || height == 0 {
        return None;
    }

    let style = (*node.stylo_element_data().primary_styles()?).clone();
    let element = node.data.downcast_element_mut()?;
    let widget_data = element.custom_widget_data_mut()?;

    let mut render_ctx = ProxyRenderContext {
        inner: render_ctx,
        resource_ids: &mut widget_data.active_resource_ids,
    };

    if widget_data.status == CustomWidgetStatus::Suspended {
        widget_data.widget.can_create_surfaces(&mut render_ctx);
        widget_data.status = CustomWidgetStatus::Active;
    }

    let widget_scene = widget_data
        .widget
        .paint(&mut render_ctx, &style, width, height, scale);

    Some(widget_scene)
}

/// A page in parts, so that it can scroll without being painted again.
#[derive(Default)]
pub struct Layers {
    /// From the back to the front, and whether each stays where it is when the page scrolls.
    pub parts: Vec<(Scene, bool)>,
    /// Where the wheel scrolls something else than the page, and whether that place stays.
    pub wheels: Vec<(kurbo::Rect, bool)>,
    /// The color behind everything.
    pub back: Option<Color>,
    /// Whether only endless animations go on, and none of them can be seen.
    pub moves_unseen: bool,
}

/// Paints a page with `margin` more pixels above and below what is visible.
pub fn paint_layers(doc: &mut BaseDocument, width: u32, height: u32, margin: f64) -> Layers {
    let mut scene = Scene::new();
    #[allow(unused_mut)]
    let mut widgets: CustomWidgetSceneMap = HashMap::new();
    #[cfg(feature = "custom-widget")]
    build_custom_widget_scenes(&mut widgets, doc, &mut scene);

    let mut painter = BlitzDomPainter::new(doc, 1.0, width, height, 0.0, 0.0, &widgets);
    painter.margin = margin;
    painter.apart = Some(render::Apart::default());
    let moving = doc.endless_motion();
    for &(id, stays_hidden) in moving.iter().flatten() {
        let known = painter.moving.entry(id).or_insert(true);
        *known &= stays_hidden;
    }
    painter.paint_scene(&mut scene);
    let apart = painter.apart.take().unwrap_or_default();
    blitz_dom::node::frame_painted();
    let moves_unseen = moving.is_some() && !motion::is_seen(&scene.commands, width, height);
    Layers {
        moves_unseen,
        parts: split(scene),
        wheels: apart.wheels.into_inner(),
        back: apart.back.get(),
    }
}

/// Splits a scene at the marks for parts that stay. What is inside of a layer can't leave it, so
/// there the marks don't count.
fn split(scene: Scene) -> Vec<(Scene, bool)> {
    let (begins, ends) = (render::mark(true), render::mark(false));
    let mut parts = Vec::new();
    let mut part = Scene::with_tolerance(scene.tolerance);
    let (mut layers, mut still) = (0_u32, 0_u32);
    for command in scene.commands {
        let turn = match &command {
            RenderCommand::PushLayer(_)
            | RenderCommand::PushClipLayer(_)
            | RenderCommand::PushMaskLayer(_) => {
                layers += 1;
                None
            }
            RenderCommand::PopLayer => {
                layers = layers.saturating_sub(1);
                None
            }
            RenderCommand::Fill(fill)
                if fill.transform == render::motion_mark(true)
                    || fill.transform == render::motion_mark(false) =>
            {
                continue;
            }
            RenderCommand::Fill(fill) if fill.transform == begins => Some(true),
            RenderCommand::Fill(fill) if fill.transform == ends => Some(false),
            _ => None,
        };
        let Some(begins) = turn else {
            part.commands.push(command);
            continue;
        };
        if layers > 0 {
            continue;
        }
        let was_still = still > 0;
        still = if begins { still + 1 } else { still - 1 };
        if (still > 0) != was_still && !part.commands.is_empty() {
            let next = Scene::with_tolerance(part.tolerance);
            parts.push((std::mem::replace(&mut part, next), was_still));
        }
    }
    if !part.commands.is_empty() {
        parts.push((part, still > 0));
    }
    parts
}
