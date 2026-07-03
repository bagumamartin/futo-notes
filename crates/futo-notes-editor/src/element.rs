//! The editor's custom `gpui::Element`: virtualized per-line layout and
//! paint, plus [`GpuiLayout`] — the production [`TextLayout`] impl that lets
//! the pure display/motion layers run over real font metrics.
//!
//! Prepaint renders through the decoration layer: concealed markers are
//! omitted from the shaped display text, styled spans become `TextRun`s
//! (bold/italic/strikethrough/mono + code background), heading lines get
//! their CSS font sizes, code-block lines a background quad. Known M-E2
//! approximation: [`GpuiLayout`] (motion metrics) shapes at the body font
//! size, so goal-x on a WRAPPED heading line can drift from the painted
//! rows until the height-map milestone threads per-line styles through it.

use std::ops::Range;

use gpui::{
    fill, point, prelude::*, px, relative, size, App, Bounds, Element, ElementId,
    ElementInputHandler, Entity, FontStyle, FontWeight, GlobalElementId, LayoutId, PaintQuad,
    Pixels, SharedString, StrikethroughStyle, Style, TextAlign, TextRun, Window, WrappedLine,
};

use crate::decor::reveal::RevealState;
use crate::decor::{line_decorations, LineStyle, StyleKind};
use crate::display::map::compose_display;
use crate::display::wrap::TextLayout;
use crate::display::{DisplayLine, MapBias};
use crate::editor::{EditorStyle, FrameLayout, FrameLine, MarkdownEditor};
use crate::parse::block::BlockMap;

/// Production text layout: wraps gpui shaping. Units are pixels.
pub(crate) struct GpuiLayout<'a> {
    window: &'a Window,
    style: &'a EditorStyle,
}

impl<'a> GpuiLayout<'a> {
    pub fn new(window: &'a Window, style: &'a EditorStyle) -> Self {
        GpuiLayout { window, style }
    }

    fn base_run(&self, len: usize) -> TextRun {
        TextRun {
            len,
            font: self.style.font.clone(),
            color: self.style.text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    fn shape(&self, text: &str, wrap_width: Option<Pixels>) -> WrappedLine {
        let shared: SharedString = text.to_string().into();
        let runs = [self.base_run(shared.len())];
        let mut lines = self
            .window
            .text_system()
            .shape_text(shared, self.style.font_size, &runs, wrap_width, None)
            .expect("shape_text on a single line");
        lines.remove(0)
    }
}

/// Byte offsets where each visual row starts (first is always 0).
pub(crate) fn row_starts(line: &WrappedLine) -> Vec<usize> {
    let mut starts = vec![0];
    for boundary in line.wrap_boundaries() {
        let run = &line.unwrapped_layout.runs[boundary.run_ix];
        starts.push(run.glyphs[boundary.glyph_ix].index);
    }
    starts
}

/// Row byte ranges covering the text.
pub(crate) fn row_ranges(line: &WrappedLine, text_len: usize) -> Vec<Range<usize>> {
    let starts = row_starts(line);
    let mut rows = Vec::with_capacity(starts.len());
    for (ix, start) in starts.iter().enumerate() {
        let end = starts.get(ix + 1).copied().unwrap_or(text_len);
        rows.push(*start..end);
    }
    rows
}

impl TextLayout for GpuiLayout<'_> {
    fn wrap(&self, text: &str, wrap_width: f32) -> Vec<Range<usize>> {
        if !wrap_width.is_finite() {
            return vec![0..text.len()];
        }
        let line = self.shape(text, Some(px(wrap_width)));
        row_ranges(&line, text.len())
    }

    fn x_in_row(&self, text: &str, row: Range<usize>, offset: usize) -> f32 {
        let line = self.shape(text, None);
        let layout = &line.unwrapped_layout;
        f32::from(layout.x_for_index(offset.clamp(row.start, row.end)))
            - f32::from(layout.x_for_index(row.start))
    }

    fn offset_for_x(&self, text: &str, row: Range<usize>, x: f32) -> usize {
        let line = self.shape(text, None);
        let layout = &line.unwrapped_layout;
        let row_start_x = layout.x_for_index(row.start);
        layout
            .closest_index_for_x(row_start_x + px(x.max(0.0)))
            .clamp(row.start, row.end)
    }
}

/// Estimated visual rows for an unshaped line (virtualization heights).
fn estimate_rows(char_count: usize, wrap_width: Pixels, font_size: Pixels) -> usize {
    let est_advance = f32::from(font_size) * 0.55;
    let cols = (f32::from(wrap_width) / est_advance).max(1.0) as usize;
    char_count.div_ceil(cols).max(1)
}

/// TextRuns covering `display_len` bytes: the base run per line style,
/// overridden by each styled display interval.
fn style_runs(
    style: &EditorStyle,
    line_style: Option<&LineStyle>,
    display_len: usize,
    spans: &[(Range<usize>, Vec<StyleKind>)],
) -> Vec<TextRun> {
    let base_font = match line_style {
        Some(LineStyle::CodeBlock(_)) => style.code_font(),
        _ => style.font.clone(),
    };
    let base = |len: usize| TextRun {
        len,
        font: base_font.clone(),
        color: style.text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let mut runs: Vec<TextRun> = Vec::new();
    let mut pos = 0usize;
    for (range, styles) in spans {
        let (start, end) = (range.start.min(display_len), range.end.min(display_len));
        if start >= end {
            continue;
        }
        if start > pos {
            runs.push(base(start - pos));
        }
        let mut run = base(end - start);
        for kind in styles {
            match kind {
                StyleKind::HeadingText(_) | StyleKind::Strong => {
                    run.font.weight = FontWeight::BOLD;
                }
                StyleKind::Emphasis => run.font.style = FontStyle::Italic,
                StyleKind::Strikethrough => {
                    run.strikethrough = Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(run.color),
                    });
                }
                StyleKind::InlineCode => {
                    run.font = style.code_font();
                    run.background_color = Some(style.code_background());
                }
                StyleKind::Wikilink { .. } | StyleKind::Link | StyleKind::Tag => {
                    run.color = style.caret_color;
                }
                kind if kind.is_marker() => run.color = style.marker_color(),
                _ => {}
            }
        }
        runs.push(run);
        pos = end;
    }
    if pos < display_len {
        runs.push(base(display_len - pos));
    }
    if runs.is_empty() {
        runs.push(base(0));
    }
    runs
}

pub struct EditorElement {
    editor: Entity<MarkdownEditor>,
}

impl EditorElement {
    pub fn new(editor: Entity<MarkdownEditor>) -> Self {
        EditorElement { editor }
    }
}

pub struct EditorPrepaint {
    lines: Vec<FrameLine>,
    quads: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    content_height: Pixels,
    scroll_top: Pixels,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = EditorPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let wrap_width = bounds.size.width;
        self.editor.update(cx, |editor, _| {
            editor.wrap_width = Some(wrap_width);
        });

        let editor = self.editor.read(cx);
        let style = editor.style.clone();
        let scroll_top = editor.scroll_top;
        let viewport = bounds.size.height;
        let line_count = editor.buffer.len_lines();
        let (sel_anchor, sel_head) = (editor.anchor, editor.head);
        let (sel_start, sel_end) = editor.ordered_selection();
        let focused = editor.focus_handle.is_focused(window);

        let blocks = BlockMap::build(&editor.buffer);
        let reveal: RevealState = editor.reveal_state(focused);
        let note_ids = editor.notes.all_note_ids();

        // Walk lines with estimated heights until the viewport is filled;
        // decorate + shape only the visible ones (real heights take over
        // from there).
        let mut lines: Vec<FrameLine> = Vec::new();
        let mut quads: Vec<PaintQuad> = Vec::new();
        let mut caret: Option<PaintQuad> = None;
        let mut y = px(0.);
        let mut content_height = px(0.);

        for doc_line in 0..line_count {
            let text = editor.buffer.line_text(doc_line);
            let est_height = style.line_height
                * estimate_rows(text.chars().count(), wrap_width, style.font_size) as f32;

            let visible = y + est_height > scroll_top && y < scroll_top + viewport;
            if visible {
                let decor = line_decorations(&editor.buffer, &blocks, doc_line, &reveal, &note_ids);
                let (display_text, segments) = compose_display(&text, &decor);
                let font_size = style.font_size_for(decor.line_style.as_ref());
                let line_height = style.line_height_for(decor.line_style.as_ref());

                // Map styled spans to display coordinates for TextRuns.
                let mapping = DisplayLine {
                    doc_line,
                    display_text: display_text.clone(),
                    segments,
                    rows: Vec::new(),
                };
                let display_spans: Vec<(Range<usize>, Vec<StyleKind>)> = decor
                    .spans
                    .iter()
                    .map(|s| {
                        (
                            mapping.display_for_doc(s.range.start, MapBias::Start)
                                ..mapping.display_for_doc(s.range.end, MapBias::End),
                            s.styles.clone(),
                        )
                    })
                    .collect();
                let runs = style_runs(
                    &style,
                    decor.line_style.as_ref(),
                    display_text.len(),
                    &display_spans,
                );

                let shared: SharedString = display_text.clone().into();
                let mut shaped = window
                    .text_system()
                    .shape_text(shared, font_size, &runs, Some(wrap_width), None)
                    .expect("shape_text on a single line");
                let wrapped = shaped.remove(0);
                let rows = row_ranges(&wrapped, display_text.len());
                let real_height = line_height * rows.len() as f32;
                let display = DisplayLine {
                    rows: rows.clone(),
                    ..mapping
                };

                // Code-block lines carry a full-width background.
                if matches!(decor.line_style, Some(LineStyle::CodeBlock(_))) {
                    quads.push(fill(
                        Bounds::new(
                            point(bounds.left(), bounds.top() + y - scroll_top),
                            size(bounds.size.width, real_height),
                        ),
                        style.code_background(),
                    ));
                }

                // Blockquote lines carry one vertical bar per nesting level.
                if let Some(LineStyle::Quote { depth }) = decor.line_style {
                    for level in 0..depth as usize {
                        let bar_x = bounds.left() + px(2.) + px(10.) * level as f32;
                        quads.push(fill(
                            Bounds::new(
                                point(bar_x, bounds.top() + y - scroll_top),
                                size(px(3.), real_height),
                            ),
                            style.marker_color(),
                        ));
                    }
                }

                // Task checkboxes render as a small square glyph (a zero-width
                // widget in the display text). Click-toggle lands in M-E4.
                for (range, w) in &decor.widgets {
                    if let crate::decor::WidgetKind::Checkbox { checked } = w {
                        let disp = display.display_for_doc(range.start, MapBias::Start);
                        if let Some(pos) = wrapped.position_for_index(disp, line_height) {
                            let sq = px(13.);
                            let origin = point(
                                bounds.left() + pos.x,
                                bounds.top() + y + pos.y - scroll_top
                                    + (line_height - sq) / 2.,
                            );
                            quads.push(fill(
                                Bounds::new(origin, size(sq, sq)),
                                if *checked {
                                    style.caret_color
                                } else {
                                    style.code_background()
                                },
                            ));
                        }
                    }
                }

                // Selection quads for this line (doc → display offsets).
                let line_start = editor.buffer.line_start_byte(doc_line);
                let line_end = line_start + text.len();
                if sel_start < sel_end && sel_start < line_end + 1 && sel_end > line_start {
                    let local_start = sel_start.saturating_sub(line_start).min(text.len());
                    let local_end = sel_end.saturating_sub(line_start).min(text.len());
                    let disp_start = display.display_for_doc(local_start, MapBias::Start);
                    let disp_end = display.display_for_doc(local_end, MapBias::End);
                    let selects_newline = sel_end > line_end;
                    let ux = |ix: usize| wrapped.unwrapped_layout.x_for_index(ix);
                    for (row_ix, row) in rows.iter().enumerate() {
                        let s = disp_start.max(row.start);
                        let e = disp_end.min(row.end);
                        if s > e || (s == e && !(selects_newline && row_ix == rows.len() - 1)) {
                            continue;
                        }
                        let row_origin_x = ux(row.start);
                        let x0 = ux(s) - row_origin_x;
                        let mut x1 = ux(e) - row_origin_x;
                        if selects_newline && row_ix == rows.len() - 1 && e == row.end {
                            x1 += px(6.); // hint that the newline is selected
                        }
                        let row_y = y + line_height * row_ix as f32 - scroll_top;
                        quads.push(fill(
                            Bounds::new(
                                point(bounds.left() + x0, bounds.top() + row_y),
                                size((x1 - x0).max(px(2.)), line_height),
                            ),
                            style.selection_color,
                        ));
                    }
                }

                // Caret.
                if focused && sel_anchor == sel_head && sel_head >= line_start && sel_head <= line_end
                {
                    let local = sel_head - line_start;
                    let disp = display.display_for_doc(local, MapBias::Start);
                    if let Some(pos) = wrapped.position_for_index(disp, line_height) {
                        caret = Some(fill(
                            Bounds::new(
                                point(
                                    bounds.left() + pos.x,
                                    bounds.top() + y + pos.y - scroll_top,
                                ),
                                size(px(1.5), line_height),
                            ),
                            style.caret_color,
                        ));
                    }
                }

                lines.push(FrameLine {
                    doc_line,
                    y,
                    wrapped,
                    display,
                    line_height,
                });
                y += real_height;
                content_height += real_height;
            } else {
                y += est_height;
                content_height += est_height;
            }
        }

        EditorPrepaint {
            lines,
            quads,
            caret,
            content_height,
            scroll_top,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        let line_height = self.editor.read(cx).style.line_height;
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );

        for quad in prepaint.quads.drain(..) {
            window.paint_quad(quad);
        }

        for line in &prepaint.lines {
            let origin = point(
                bounds.left(),
                bounds.top() + line.y - prepaint.scroll_top,
            );
            line.wrapped
                .paint(origin, line.line_height, TextAlign::Left, None, window, cx)
                .ok();
        }

        if let Some(caret) = prepaint.caret.take() {
            window.paint_quad(caret);
        }

        // Hand the frame back for mouse/IME hit-testing.
        let frame = FrameLayout {
            bounds,
            line_height,
            scroll_top: prepaint.scroll_top,
            content_height: prepaint.content_height,
            lines: std::mem::take(&mut prepaint.lines),
        };
        self.editor.update(cx, |editor, _| {
            editor.last_frame = Some(frame);
        });
    }
}
