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
    fill, point, prelude::*, px, quad, relative, size, App, BorderStyle, Bounds, CursorStyle,
    Element, ElementId, ElementInputHandler, Entity, FontStyle, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, LayoutId, PaintQuad, Pixels, ShapedLine, SharedString, StrikethroughStyle,
    Style, TextAlign, TextRun, Window, WrappedLine,
};

use crate::decor::reveal::RevealState;
use crate::decor::{line_decorations, syntax, BlockRole, LineDecor, LineStyle, StyleKind, WidgetKind};
use crate::display::map::{compose_display, compose_display_with};
use crate::display::wrap::TextLayout;
use crate::display::{DisplayLine, MapBias};
use crate::editor::{EditorStyle, FrameLayout, FrameLine, LinkHit, MarkdownEditor, TableCellBox, TableEdit};
use crate::parse::inline::{parse_inline, InlineKind};
use crate::parse::table::{Align, ParsedTable};

/// Block-widget metrics. `HR_WIDGET_HEIGHT` matches the TS constant (the
/// widget's total vertical footprint); image heights mirror `ImageWidget`
/// (estimated 200, measured capped at the CSS max-height 300).
const HR_WIDGET_HEIGHT: f32 = 50.;
const IMAGE_ESTIMATED_HEIGHT: f32 = 200.;
const MAX_IMAGE_HEIGHT: f32 = 300.;
const TABLE_CELL_PAD_X: f32 = 8.;
const TABLE_ROW_PAD_Y: f32 = 4.;

/// Blockquote layout: each nesting level indents the line's text by
/// `QUOTE_STEP`; that level's gutter bar (`QUOTE_BAR_WIDTH` wide) sits
/// `QUOTE_BAR_LEFT` into its column, leaving a clear gap before the text so
/// the bar never intersects a glyph (the old bug) and nested levels separate.
const QUOTE_STEP: f32 = 22.;
const QUOTE_BAR_LEFT: f32 = 4.;
const QUOTE_BAR_WIDTH: f32 = 3.;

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
        // Heading text drives per-level weight + color (the shaped line already
        // carries the per-level font size). A Strong mark on the SAME run —
        // `**bold**` inside a heading — goes heavier than the heading itself.
        let heading_level = styles.iter().find_map(|k| match k {
            StyleKind::HeadingText(l) => Some(*l),
            _ => None,
        });
        if let Some(level) = heading_level {
            run.color = style.heading_color(level);
            run.font.weight = if styles.iter().any(|k| matches!(k, StyleKind::Strong)) {
                FontWeight::BLACK
            } else {
                EditorStyle::heading_weight(level)
            };
        }
        for kind in styles {
            match kind {
                // Heading weight/color handled in the pre-scan above.
                StyleKind::HeadingText(_) => {}
                StyleKind::Strong => {
                    if heading_level.is_none() {
                        run.font.weight = FontWeight::BOLD;
                    }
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
                StyleKind::Wikilink { .. }
                | StyleKind::Link
                | StyleKind::Autolink
                | StyleKind::Tag => {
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

/// TextRuns for a fenced-code CONTENT line: `code_font` throughout, with each
/// tokenizer span recolored by its [`syntax::SyntaxClass`]. Gaps (plain
/// identifiers, punctuation, whitespace) fall back to the base code color.
/// Tokens are line-local display offsets (display == source for code lines).
fn code_syntax_runs(
    style: &EditorStyle,
    display_len: usize,
    tokens: &[(Range<usize>, syntax::SyntaxClass)],
) -> Vec<TextRun> {
    let font = style.code_font();
    let run = |len: usize, color: gpui::Hsla| TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs: Vec<TextRun> = Vec::new();
    let mut pos = 0usize;
    for (range, class) in tokens {
        let (s, e) = (range.start.min(display_len), range.end.min(display_len));
        if s < pos || s >= e {
            continue;
        }
        if s > pos {
            runs.push(run(s - pos, style.text_color));
        }
        runs.push(run(e - s, style.syntax_color(*class)));
        pos = e;
    }
    if pos < display_len {
        runs.push(run(display_len - pos, style.text_color));
    }
    if runs.is_empty() {
        runs.push(run(0, style.text_color));
    }
    runs
}

/// Display text + runs for ONE table cell: inline markdown (emphasis /
/// strong / strike / code) through the existing inline parser, with the
/// marker characters concealed — the per-cell rendering the spec's read-only
/// table widget needs (in-place editing is M-E6).
fn cell_display_runs(
    style: &EditorStyle,
    text: &str,
    bold: bool,
) -> (SharedString, Vec<TextRun>) {
    let spans = parse_inline(text);
    let mut conceals: Vec<Range<usize>> = Vec::new();
    let mut marks: Vec<(Range<usize>, InlineKind)> = Vec::new();
    for span in &spans {
        conceals.push(span.open_marker.clone());
        conceals.push(span.close_marker.clone());
        marks.push((span.content(), span.kind));
    }
    conceals.sort_by_key(|r| r.start);

    let base = |len: usize| {
        let mut font = style.font.clone();
        if bold {
            font.weight = FontWeight::BOLD;
        }
        TextRun {
            len,
            font,
            color: style.text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    };

    let mut display = String::new();
    let mut runs: Vec<TextRun> = Vec::new();
    let mut pos = 0usize;
    let mut conceal_ix = 0usize;
    while pos < text.len() {
        if conceal_ix < conceals.len() && conceals[conceal_ix].start == pos {
            pos = conceals[conceal_ix].end;
            conceal_ix += 1;
            continue;
        }
        let next = conceals
            .get(conceal_ix)
            .map(|r| r.start)
            .unwrap_or(text.len());
        let piece = &text[pos..next];
        let mut run = base(piece.len());
        for (range, kind) in &marks {
            if range.start <= pos && next <= range.end {
                match kind {
                    InlineKind::Emphasis => run.font.style = FontStyle::Italic,
                    InlineKind::Strong => run.font.weight = FontWeight::BOLD,
                    InlineKind::Strikethrough => {
                        run.strikethrough = Some(StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(run.color),
                        });
                    }
                    InlineKind::Code => {
                        run.font = style.code_font();
                        run.background_color = Some(style.code_background());
                    }
                }
            }
        }
        display.push_str(piece);
        runs.push(run);
        pos = next;
    }
    if runs.is_empty() {
        runs.push(base(0));
    }
    (display.into(), runs)
}

/// One extra shaped one-line text to paint (table cells, image alt text).
struct ExtraText {
    shaped: ShapedLine,
    origin: gpui::Point<Pixels>,
    line_height: Pixels,
}

pub struct EditorElement {
    editor: Entity<MarkdownEditor>,
}

impl EditorElement {
    pub fn new(editor: Entity<MarkdownEditor>) -> Self {
        EditorElement { editor }
    }

    /// Lay out + queue paint for a block-widget line (HR rule, read-only
    /// table grid, block image placeholder). Returns the line's height.
    /// Table continuation lines are zero-height (the region renders as ONE
    /// widget on its first line).
    #[allow(clippy::too_many_arguments)]
    fn prepaint_block_widget(
        role: BlockRole,
        decor: &LineDecor,
        doc_line: usize,
        text: &str,
        y: Pixels,
        bounds: Bounds<Pixels>,
        scroll_top: Pixels,
        wrap_width: Pixels,
        style: &EditorStyle,
        images: &dyn crate::editor::ImageStore,
        table_edit: Option<&TableEdit>,
        window: &mut Window,
        lines: &mut Vec<FrameLine>,
        quads: &mut Vec<PaintQuad>,
        texts: &mut Vec<ExtraText>,
    ) -> Pixels {
        if role == BlockRole::TableCont {
            return px(0.);
        }

        let top = bounds.top() + y - scroll_top;
        let mut table_cells: Vec<TableCellBox> = Vec::new();
        let real_height = match role {
            BlockRole::Hr => {
                // A 2px rule vertically centered in the widget's 50px
                // footprint (TS `HorizontalRuleWidget`).
                let h = px(HR_WIDGET_HEIGHT);
                let rule_y = top + (h - px(2.)) / 2.;
                quads.push(fill(
                    Bounds::new(
                        point(bounds.left() + px(4.), rule_y),
                        size(bounds.size.width - px(8.), px(2.)),
                    ),
                    style.marker_color(),
                ));
                h
            }
            BlockRole::TableFirst => {
                let table = decor.widgets.iter().find_map(|(_, w)| match w {
                    WidgetKind::Table(t) => Some(t),
                    _ => None,
                });
                // The focused cell overlay draws only for THIS region.
                let focus = table_edit.filter(|te| te.header_line == doc_line);
                match table {
                    Some(table) => Self::prepaint_table(
                        table, top, bounds, wrap_width, style, focus, window, quads, texts,
                        &mut table_cells,
                    ),
                    None => style.line_height,
                }
            }
            BlockRole::Image => {
                let (alt, src) = decor
                    .widgets
                    .iter()
                    .find_map(|(_, w)| match w {
                        WidgetKind::Image { alt, src } => Some((alt.as_str(), src.as_str())),
                        _ => None,
                    })
                    .unwrap_or(("", ""));
                // Measured size (capped at the CSS max-height) when the
                // store knows it; the 200px estimate otherwise — the same
                // estimated→measured transition the TS dimension cache does.
                let (box_w, box_h) = match images.measured_size(src) {
                    Some((w, h)) => {
                        let mut w = w as f32;
                        let mut h = h as f32;
                        if h > MAX_IMAGE_HEIGHT {
                            w = (w * (MAX_IMAGE_HEIGHT / h)).round();
                            h = MAX_IMAGE_HEIGHT;
                        }
                        (px(w).min(wrap_width), px(h))
                    }
                    None => (wrap_width.min(px(480.)), px(IMAGE_ESTIMATED_HEIGHT)),
                };
                // Bordered placeholder carrying the alt text (real decode is
                // the shell's ImageStore concern; the seam is in place).
                let box_bounds = Bounds::new(point(bounds.left(), top), size(box_w, box_h));
                quads.push(fill(box_bounds, style.code_background()));
                let border = style.marker_color();
                let bw = px(1.);
                quads.push(fill(
                    Bounds::new(box_bounds.origin, size(box_w, bw)),
                    border,
                ));
                quads.push(fill(
                    Bounds::new(point(box_bounds.left(), box_bounds.bottom() - bw), size(box_w, bw)),
                    border,
                ));
                quads.push(fill(
                    Bounds::new(box_bounds.origin, size(bw, box_h)),
                    border,
                ));
                quads.push(fill(
                    Bounds::new(point(box_bounds.right() - bw, box_bounds.top()), size(bw, box_h)),
                    border,
                ));
                let label = if alt.is_empty() { src } else { alt };
                let (cell_text, runs) = cell_display_runs(style, label, false);
                let shaped = window
                    .text_system()
                    .shape_line(cell_text, style.font_size, &runs, None);
                texts.push(ExtraText {
                    shaped,
                    origin: point(box_bounds.left() + px(10.), top + px(8.)),
                    line_height: style.line_height,
                });
                box_h
            }
            BlockRole::TableCont => unreachable!("handled above"),
        };

        // The frame line: empty/substituted display text shaped UNWRAPPED
        // (one visual row), with the widget height as the row height so the
        // mouse path maps clicks onto this line correctly.
        let (display_text, segments) = compose_display(text, decor);
        let shared: SharedString = display_text.clone().into();
        let run_len = shared.len();
        let base_run = TextRun {
            len: run_len,
            font: style.font.clone(),
            color: style.text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut shaped = window
            .text_system()
            .shape_text(shared, style.font_size, &[base_run], None, None)
            .expect("shape_text on a single line");
        let wrapped = shaped.remove(0);
        let display = DisplayLine {
            doc_line,
            display_text: display_text.clone(),
            segments,
            rows: Vec::from([0..display_text.len()]),
        };
        lines.push(FrameLine {
            doc_line,
            y,
            wrapped,
            display,
            line_height: real_height,
            indent: px(0.),
            checkboxes: Vec::new(),
            links: Vec::new(),
            block: Some(role),
            table_cells,
        });
        real_height
    }

    /// Read-only table grid: header row + body rows, per-cell inline
    /// markdown runs, alignment-aware, with header background and rules.
    #[allow(clippy::too_many_arguments)]
    fn prepaint_table(
        table: &ParsedTable,
        top: Pixels,
        bounds: Bounds<Pixels>,
        wrap_width: Pixels,
        style: &EditorStyle,
        focus: Option<&TableEdit>,
        window: &mut Window,
        quads: &mut Vec<PaintQuad>,
        texts: &mut Vec<ExtraText>,
        cells: &mut Vec<TableCellBox>,
    ) -> Pixels {
        let ncols = table.headers.len();
        let row_h = style.line_height + px(TABLE_ROW_PAD_Y * 2.);
        let nrows = table.rows.len() + 1; // header included

        // Shape every cell, tracking per-column content widths.
        let mut shaped_rows: Vec<Vec<ShapedLine>> = Vec::with_capacity(nrows);
        let mut col_widths: Vec<Pixels> = vec![px(0.); ncols];
        let all_rows =
            std::iter::once(&table.headers).chain(table.rows.iter());
        for (row_ix, row) in all_rows.enumerate() {
            let mut shaped_row = Vec::with_capacity(ncols);
            for (col_ix, cell) in row.iter().enumerate() {
                let (cell_text, runs) = cell_display_runs(style, &cell.content, row_ix == 0);
                let shaped = window
                    .text_system()
                    .shape_line(cell_text, style.font_size, &runs, None);
                if col_ix < ncols {
                    col_widths[col_ix] = col_widths[col_ix].max(shaped.width);
                }
                shaped_row.push(shaped);
            }
            shaped_rows.push(shaped_row);
        }
        let pad = px(TABLE_CELL_PAD_X);
        let table_w: Pixels = col_widths
            .iter()
            .fold(px(0.), |acc, w| acc + *w + pad * 2.)
            .min(wrap_width.max(px(0.)));
        let table_h = row_h * nrows as f32;

        // Header background + horizontal rules + outer border.
        let border = style.marker_color();
        quads.push(fill(
            Bounds::new(point(bounds.left(), top), size(table_w, row_h)),
            style.code_background(),
        ));
        for row_ix in 0..=nrows {
            quads.push(fill(
                Bounds::new(
                    point(bounds.left(), top + row_h * row_ix as f32),
                    size(table_w, px(1.)),
                ),
                border,
            ));
        }
        quads.push(fill(
            Bounds::new(point(bounds.left(), top), size(px(1.), table_h)),
            border,
        ));
        quads.push(fill(
            Bounds::new(point(bounds.left() + table_w - px(1.), top), size(px(1.), table_h)),
            border,
        ));

        // Cell texts (alignment-aware within their columns). Each cell records
        // its hit rect; the focused cell renders the live in-place editor
        // (raw text + caret + selection) instead of its static rendering.
        for (row_ix, shaped_row) in shaped_rows.iter().enumerate() {
            let row_id = row_ix as isize - 1; // row_ix 0 = header (row -1)
            let row_top = top + row_h * row_ix as f32;
            let mut col_x = bounds.left();
            for (col_ix, shaped) in shaped_row.iter().enumerate() {
                let col_w = col_widths.get(col_ix).copied().unwrap_or(px(0.));
                let cell_w = col_w + pad * 2.;
                let cell_bounds = Bounds::new(point(col_x, row_top), size(cell_w, row_h));
                cells.push(TableCellBox {
                    row: row_id,
                    col: col_ix,
                    bounds: cell_bounds,
                });

                if focus.is_some_and(|te| te.row == row_id && te.col == col_ix) {
                    Self::paint_focused_cell(
                        focus.unwrap(),
                        cell_bounds,
                        pad,
                        row_ix == 0,
                        style,
                        window,
                        quads,
                        texts,
                    );
                } else {
                    let align = table
                        .alignments
                        .get(col_ix)
                        .copied()
                        .unwrap_or(Align::Left);
                    let free = (col_w - shaped.width).max(px(0.));
                    let x_off = match align {
                        Align::Left => px(0.),
                        Align::Center => free / 2.,
                        Align::Right => free,
                    };
                    texts.push(ExtraText {
                        shaped: shaped.clone(),
                        origin: point(col_x + pad + x_off, row_top + px(TABLE_ROW_PAD_Y)),
                        line_height: style.line_height,
                    });
                }
                col_x += cell_w;
            }
        }
        table_h
    }

    /// Paint the focused in-place cell editor: an input border, the RAW cell
    /// text being edited (markdown source), the selection highlight, and the
    /// caret.
    #[allow(clippy::too_many_arguments)]
    fn paint_focused_cell(
        te: &TableEdit,
        cell: Bounds<Pixels>,
        pad: Pixels,
        header: bool,
        style: &EditorStyle,
        window: &mut Window,
        quads: &mut Vec<PaintQuad>,
        texts: &mut Vec<ExtraText>,
    ) {
        let border = style.caret_color;
        let bw = px(1.5);
        quads.push(fill(Bounds::new(cell.origin, size(cell.size.width, bw)), border));
        quads.push(fill(
            Bounds::new(point(cell.left(), cell.bottom() - bw), size(cell.size.width, bw)),
            border,
        ));
        quads.push(fill(Bounds::new(cell.origin, size(bw, cell.size.height)), border));
        quads.push(fill(
            Bounds::new(point(cell.right() - bw, cell.top()), size(bw, cell.size.height)),
            border,
        ));

        let mut font = style.font.clone();
        if header {
            font.weight = FontWeight::BOLD;
        }
        let shared: SharedString = te.text.clone().into();
        let run = TextRun {
            len: shared.len(),
            font,
            color: style.text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(shared, style.font_size, &[run], None);

        let text_x = cell.left() + pad;
        let text_y = cell.top() + px(TABLE_ROW_PAD_Y);
        let len = te.text.len();

        let (s, e) = (te.anchor.min(te.head).min(len), te.anchor.max(te.head).min(len));
        if s < e {
            let x0 = shaped.x_for_index(s);
            let x1 = shaped.x_for_index(e);
            quads.push(fill(
                Bounds::new(point(text_x + x0, text_y), size((x1 - x0).max(px(1.)), style.line_height)),
                style.selection_color,
            ));
        }

        texts.push(ExtraText {
            shaped: shaped.clone(),
            origin: point(text_x, text_y),
            line_height: style.line_height,
        });

        let caret_x = shaped.x_for_index(te.head.min(len));
        quads.push(fill(
            Bounds::new(point(text_x + caret_x, text_y), size(px(1.5), style.line_height)),
            style.caret_color,
        ));
    }
}

pub struct EditorPrepaint {
    lines: Vec<FrameLine>,
    quads: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    content_height: Pixels,
    scroll_top: Pixels,
    /// Extra one-line texts (table cells, image alt) painted after quads.
    texts: Vec<ExtraText>,
    /// Hitboxes that show a pointing-hand cursor (links, checkboxes).
    pointer_hitboxes: Vec<Hitbox>,
    /// Caret-follow request: bring [`Self::caret_band`] into view in `paint`.
    want_scroll: bool,
    /// The caret row's vertical band (content coords) when `want_scroll`.
    caret_band: Option<(Pixels, Pixels)>,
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
        // Caret-follow (block:"nearest"): when a caret-moving edit/motion asked
        // to keep the caret visible, record the caret line's vertical band as
        // the walk lays it out; `paint` applies the scroll after the frame.
        let want_scroll = editor.pending_scroll_to_caret;
        let caret_doc_line = editor.buffer.byte_to_line(sel_head);
        let mut caret_band: Option<(Pixels, Pixels)> = None;
        let (sel_start, sel_end) = editor.ordered_selection();
        let focused = editor.focus_handle.is_focused(window);

        let blocks = &editor.blocks;
        let reveal: RevealState = editor.reveal_state(focused);
        let note_ids = editor.notes.all_note_ids();

        // Walk lines with estimated heights until the viewport is filled;
        // decorate + shape only the visible ones (real heights take over
        // from there).
        let mut lines: Vec<FrameLine> = Vec::new();
        let mut quads: Vec<PaintQuad> = Vec::new();
        let mut texts: Vec<ExtraText> = Vec::new();
        let mut pointer_hitboxes: Vec<Hitbox> = Vec::new();
        let mut caret: Option<PaintQuad> = None;
        let mut y = px(0.);
        let mut content_height = px(0.);

        for doc_line in 0..line_count {
            let text = editor.buffer.line_text(doc_line);
            let est_height = style.line_height
                * estimate_rows(text.chars().count(), wrap_width, style.font_size) as f32;

            let visible = y + est_height > scroll_top && y < scroll_top + viewport;
            if visible {
                let decor = line_decorations(&editor.buffer, blocks, doc_line, &reveal, &note_ids);

                // ── Block widget lines (HR / table / block image) ──
                if let Some(role) = decor.block {
                    let real_height = Self::prepaint_block_widget(
                        role,
                        &decor,
                        doc_line,
                        &text,
                        y,
                        bounds,
                        scroll_top,
                        wrap_width,
                        &style,
                        editor.images.as_ref(),
                        editor.table_edit.as_ref(),
                        window,
                        &mut lines,
                        &mut quads,
                        &mut texts,
                    );
                    if want_scroll && doc_line == caret_doc_line {
                        caret_band = Some((y, y + real_height));
                    }
                    y += real_height;
                    content_height += real_height;
                    continue;
                }

                // Shape with the PAINT projection: checkbox widgets reserve
                // glyph space so the painted square sits in its own slot
                // instead of overlapping the task text.
                let (display_text, segments) =
                    compose_display_with(&text, &decor, WidgetKind::paint_text);
                let font_size = style.font_size_for(decor.line_style.as_ref());
                let line_height = style.line_height_for(decor.line_style.as_ref());

                // Blockquote lines indent their text by nesting depth so the
                // gutter bars sit to the LEFT of the text (see QUOTE_STEP).
                let line_indent = match decor.line_style {
                    Some(LineStyle::Quote { depth }) => px(QUOTE_STEP * depth as f32),
                    _ => px(0.),
                };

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
                // Fenced-code content lines get paint-time syntax highlighting
                // (code_lang is Some only for interior lines); everything else
                // uses the standard decoration runs.
                let runs = match &decor.code_lang {
                    Some(lang) => {
                        let tokens = syntax::highlight_line(lang, &display_text);
                        code_syntax_runs(&style, display_text.len(), &tokens)
                    }
                    None => style_runs(
                        &style,
                        decor.line_style.as_ref(),
                        display_text.len(),
                        &display_spans,
                    ),
                };

                let shared: SharedString = display_text.clone().into();
                let mut shaped = window
                    .text_system()
                    .shape_text(
                        shared,
                        font_size,
                        &runs,
                        Some((wrap_width - line_indent).max(px(1.))),
                        None,
                    )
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

                // Blockquote lines carry one vertical bar per nesting level,
                // each seated in its own indent column (QUOTE_STEP) so the bar
                // sits left of the text with a gap instead of over the glyphs.
                if let Some(LineStyle::Quote { depth }) = decor.line_style {
                    for level in 0..depth as usize {
                        let bar_x =
                            bounds.left() + px(QUOTE_STEP * level as f32 + QUOTE_BAR_LEFT);
                        quads.push(fill(
                            Bounds::new(
                                point(bar_x, bounds.top() + y - scroll_top),
                                size(px(QUOTE_BAR_WIDTH), real_height),
                            ),
                            style.quote_bar(),
                        ));
                    }
                }

                // Task checkboxes render as a small square glyph (a zero-width
                // widget in the display text); each records an inflated hit
                // target so a click toggles it (without moving the caret).
                let mut checkboxes: Vec<Bounds<Pixels>> = Vec::new();
                for (range, w) in &decor.widgets {
                    if let WidgetKind::Checkbox { checked } = w {
                        let disp = display.display_for_doc(range.start, MapBias::Start);
                        if let Some(pos) = wrapped.position_for_index(disp, line_height) {
                            let sq = px(14.);
                            let radius = px(4.);
                            let origin = point(
                                bounds.left() + line_indent + pos.x,
                                bounds.top() + y + pos.y - scroll_top
                                    + (line_height - sq) / 2.,
                            );
                            let box_bounds = Bounds::new(origin, size(sq, sq));
                            if *checked {
                                // Accent-filled rounded box (border == fill so the
                                // footprint doesn't shift on toggle) + a bold ✓.
                                let accent = style.checkbox_checked_bg();
                                quads.push(quad(
                                    box_bounds,
                                    radius,
                                    accent,
                                    px(1.5),
                                    accent,
                                    BorderStyle::Solid,
                                ));
                                let mut check_font = style.font.clone();
                                check_font.weight = FontWeight::BOLD;
                                let check_run = TextRun {
                                    len: "✓".len(),
                                    font: check_font,
                                    color: style.checkbox_check(),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                };
                                let shaped_check = window.text_system().shape_line(
                                    "✓".into(),
                                    px(11.),
                                    &[check_run],
                                    None,
                                );
                                let dx = (sq - shaped_check.width).max(px(0.)) / 2.;
                                // line_height == sq → ShapedLine::paint vertically
                                // centers the glyph inside the box.
                                texts.push(ExtraText {
                                    shaped: shaped_check,
                                    origin: point(box_bounds.left() + dx, box_bounds.top()),
                                    line_height: sq,
                                });
                            } else {
                                // Empty rounded box: visible border, subtle fill.
                                quads.push(quad(
                                    box_bounds,
                                    radius,
                                    style.checkbox_fill(),
                                    px(1.5),
                                    style.checkbox_border(),
                                    BorderStyle::Solid,
                                ));
                            }
                            // TS wrapper gives a ~28px tap target.
                            let hit = Bounds::centered_at(
                                box_bounds.center(),
                                size(px(24.), px(24.)),
                            );
                            pointer_hitboxes
                                .push(window.insert_hitbox(hit, HitboxBehavior::Normal));
                            checkboxes.push(hit);
                        }
                    }
                }

                // Clickable spans: wikilinks (incl. display-substituted ones)
                // and [text](url) links. Stored as display ranges for the
                // mouse path; each visible row segment gets a pointer hitbox.
                let mut links: Vec<(Range<usize>, LinkHit)> = Vec::new();
                for span in &decor.spans {
                    let is_wikilink = span
                        .styles
                        .iter()
                        .any(|s| matches!(s, StyleKind::Wikilink { .. }));
                    let hit = if is_wikilink {
                        let target = span
                            .attrs
                            .iter()
                            .find(|(k, _)| k == "data-wikilink")
                            .map(|(_, v)| v.clone())
                            .unwrap_or_default();
                        let resolved = futo_notes_model::resolve_wikilink(&target, &note_ids);
                        LinkHit::Wikilink { target, resolved }
                    } else if let Some((_, url)) =
                        span.attrs.iter().find(|(k, _)| k == "data-url")
                    {
                        LinkHit::Url(url.clone())
                    } else {
                        continue;
                    };
                    let disp_range = display.display_for_doc(span.range.start, MapBias::Start)
                        ..display.display_for_doc(span.range.end, MapBias::End);
                    links.push((disp_range, hit));
                }
                for (range, w) in &decor.widgets {
                    if let WidgetKind::WikilinkDisplay { target, .. } = w {
                        let resolved = futo_notes_model::resolve_wikilink(target, &note_ids);
                        let disp_range = display.display_for_doc(range.start, MapBias::Start)
                            ..display.display_for_doc(range.end, MapBias::End);
                        links.push((
                            disp_range,
                            LinkHit::Wikilink {
                                target: target.clone(),
                                resolved,
                            },
                        ));
                    }
                }
                for (disp_range, _) in &links {
                    let ux = |ix: usize| wrapped.unwrapped_layout.x_for_index(ix);
                    for (row_ix, row) in rows.iter().enumerate() {
                        let s = disp_range.start.max(row.start);
                        let e = disp_range.end.min(row.end);
                        if s >= e {
                            continue;
                        }
                        let row_origin_x = ux(row.start);
                        let hit = Bounds::new(
                            point(
                                bounds.left() + line_indent + ux(s) - row_origin_x,
                                bounds.top() + y + line_height * row_ix as f32 - scroll_top,
                            ),
                            size(ux(e) - ux(s), line_height),
                        );
                        pointer_hitboxes.push(window.insert_hitbox(hit, HitboxBehavior::Normal));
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
                                point(bounds.left() + line_indent + x0, bounds.top() + row_y),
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
                                    bounds.left() + line_indent + pos.x,
                                    bounds.top() + y + pos.y - scroll_top,
                                ),
                                size(px(1.5), line_height),
                            ),
                            style.caret_color,
                        ));
                    }
                }

                // Caret-follow band: the visual ROW the caret sits on (so a
                // wrapped line reveals just the caret's row, not the whole line).
                if want_scroll && doc_line == caret_doc_line {
                    let local = sel_head.saturating_sub(line_start).min(text.len());
                    let disp = display.display_for_doc(local, MapBias::Start);
                    let row_y = wrapped
                        .position_for_index(disp, line_height)
                        .map_or(px(0.), |p| p.y);
                    caret_band = Some((y + row_y, y + row_y + line_height));
                }

                lines.push(FrameLine {
                    doc_line,
                    y,
                    wrapped,
                    display,
                    line_height,
                    indent: line_indent,
                    checkboxes,
                    links,
                    block: None,
                    table_cells: Vec::new(),
                });
                y += real_height;
                content_height += real_height;
            } else {
                if want_scroll && doc_line == caret_doc_line {
                    caret_band = Some((y, y + est_height));
                }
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
            texts,
            pointer_hitboxes,
            want_scroll,
            caret_band,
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
            // Block widget lines paint their own content (rule/grid/box) via
            // quads + extra texts; their (empty) display text needs no pass.
            if line.block.is_some() {
                continue;
            }
            let origin = point(
                bounds.left() + line.indent,
                bounds.top() + line.y - prepaint.scroll_top,
            );
            line.wrapped
                .paint(origin, line.line_height, TextAlign::Left, None, window, cx)
                .ok();
        }

        // Table cells / image alt labels.
        for extra in prepaint.texts.drain(..) {
            extra
                .shaped
                .paint(extra.origin, extra.line_height, window, cx)
                .ok();
        }

        // Pointer cursor over links and checkboxes.
        for hitbox in &prepaint.pointer_hitboxes {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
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
        let want_scroll = prepaint.want_scroll;
        let caret_band = prepaint.caret_band;
        let content_height = prepaint.content_height;
        let painted_scroll = prepaint.scroll_top;
        let viewport = bounds.size.height;
        self.editor.update(cx, |editor, cx| {
            editor.last_frame = Some(frame);
            // Caret-follow: this is a single-shot request — clear it whether or
            // not the scroll moves, so it can't loop across frames. When the
            // caret band lies outside the viewport, scroll block:"nearest" and
            // repaint once to settle (the newly-visible line re-shapes then).
            if want_scroll {
                editor.pending_scroll_to_caret = false;
                if let Some((top, bottom)) = caret_band {
                    let max = (content_height - viewport).max(px(0.));
                    let target = px(crate::motion::nearest_scroll(
                        f32::from(top),
                        f32::from(bottom),
                        f32::from(viewport),
                        f32::from(painted_scroll),
                    ))
                    .min(max);
                    if (editor.scroll_top - target).abs() > px(0.5) {
                        editor.scroll_top = target;
                        cx.notify();
                    }
                }
            }
        });
    }
}
