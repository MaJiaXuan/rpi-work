//! Inert local rendering. SVG is an in-memory intermediate only. No image
//! resources, file lookups, link actions or author-supplied renderer settings.
use mermaid_rs_renderer::{
    DiagramKind, LayoutConfig, Theme, compute_layout, layout::DiagramData, measure_svg_dimensions,
    parse_mermaid_strict, render::render_svg_with_dimensions,
};
use resvg::{tiny_skia, usvg};
use std::sync::{Arc, OnceLock};

pub(super) const MAX_BYTES: usize = 12 * 1024;
const MAX_PIXELS: f32 = 3_000_000.;
const MAX_SIDE: f32 = 3072.;

fn layout_svg(code: &str, dark: bool) -> Option<String> {
    if code.len() > MAX_BYTES
        || code.contains("%%{")
        || code.lines().count() > 160
        || code.lines().any(|line| line.len() > 1024)
        || code.matches('&').count() > 64
    {
        return None;
    }
    let mut graph = parse_mermaid_strict(code).ok()?.graph;
    // Limit layout cost before routing edges. Only enable families with
    // bounded inputs, e.g. block diagrams can request arbitrary grid sizes.
    use DiagramKind::*;
    let usable = match graph.kind {
        Flowchart | Class | State | Er => !graph.nodes.is_empty(),
        Sequence => !graph.sequence_participants.is_empty(),
        Mindmap => (1..=100).contains(&graph.mindmap.nodes.len()),
        Pie => !graph.pie_slices.is_empty(),
        Timeline => !graph.timeline.events.is_empty(),
        Gantt => !graph.gantt_tasks.is_empty(),
        XYChart => !graph.xychart.series.is_empty(),
        GitGraph | Journey | Quadrant | Requirement => true,
        _ => false,
    };
    if !usable || graph.nodes.len() > 100 || graph.edges.len() > 160 || graph.subgraphs.len() > 20 {
        return None;
    }
    graph.node_links.clear();
    let mut theme = if dark { Theme::dark() } else { Theme::modern() };
    theme.font_family = "Arial, DejaVu Sans, Liberation Sans, PingFang SC, Microsoft YaHei, Noto Sans CJK SC, sans-serif".into();
    let config = LayoutConfig::default();
    let layout = compute_layout(&graph, &theme, &config);
    if matches!(layout.diagram, DiagramData::Error(_)) {
        return None;
    }
    let size = measure_svg_dimensions(&layout, &config, None);
    if ![size.width, size.height]
        .into_iter()
        .all(|side| (1.0..=16_384.).contains(&side))
    {
        return None;
    }
    let svg = render_svg_with_dimensions(&layout, &theme, &config, Some((size.width, size.height)));
    (svg.len() <= 2 * 1024 * 1024).then_some(svg)
}

fn rasterize(svg: &str, dark: bool) -> Option<image::RgbaImage> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fonts = FONTS.get_or_init(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        Arc::new(fonts)
    });
    if fonts.is_empty() {
        return None;
    }
    let options = usvg::Options {
        fontdb: fonts.clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).ok()?;
    if tree.root().children().is_empty() {
        return None;
    }
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = 2.0_f32
        .min(MAX_SIDE / w.max(h))
        .min((MAX_PIXELS / (w * h)).sqrt());
    let (width, height) = ((scale * w).ceil() as u32, (scale * h).ceil() as u32);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    pixmap.fill(if dark {
        tiny_skia::Color::from_rgba8(51, 51, 51, 255)
    } else {
        tiny_skia::Color::WHITE
    });
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    image::RgbaImage::from_raw(width, height, pixmap.take())
}

pub(super) fn render(code: &str, dark: bool) -> Option<image::RgbaImage> {
    let svg = layout_svg(code, dark)?;
    rasterize(&svg, dark)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_diagrams_have_visible_content_in_both_themes() {
        for source in [
            "flowchart LR\nA[开始] --> B{通过吗？}\nB -->|是| C[完成]\nB -->|否| A",
            "graph TD; A-->B",
            "sequenceDiagram\nAlice->>Bob: 你好\nBob-->>Alice: OK",
            "classDiagram\nAnimal <|-- Duck",
            "stateDiagram-v2\n[*] --> Ready\nReady --> [*]",
            "erDiagram\nCUSTOMER ||--o{ ORDER : places",
            "pie title Items\n  \"Yes\" : 3\n  \"No\" : 7",
            "mindmap\n  root((Root))\n    A\n    B",
        ] {
            for dark in [false, true] {
                let image = render(source, dark).unwrap_or_else(|| panic!("{source}"));
                assert!(image.width() <= 3072 && image.height() <= 3072);
                assert!(
                    image
                        .pixels()
                        .filter(|p| *p != image.get_pixel(0, 0))
                        .take(100)
                        .count()
                        == 100,
                    "{source}"
                );
            }
        }
    }
    #[test]
    fn unsupported_or_excessive_input_falls_back_to_source() {
        for code in [
            "",
            "not a diagram",
            "flowchart TD\n-->B",
            "flowchart LR\nsubgraph A\nB-->C",
            "%%{init:{}}%%\nflowchart TD\nA-->B",
            "block-beta\ncolumns 999999",
            &"flowchart LR\nA-->B\n".repeat(200),
        ] {
            assert!(render(code, false).is_none(), "{code}");
        }
        let many = (0..101)
            .map(|i| format!("A{i}-->A{}\n", i + 1))
            .collect::<String>();
        assert!(render(&format!("flowchart LR\n{many}"), false).is_none());
    }
}
