//! 同梱の字体にない文字の代わりの字体を覚えて使い回しても、既定の選び方と同じに描く。
use resvg::{tiny_skia, usvg};
use yy_draw::render::Renderer;

const FONT: &[u8] = include_bytes!("../../yy-win/fonts/UDEVGothic-Regular.ttf");

fn svg(text: &str) -> String {
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='240' height='40' viewBox='0 0 240 40'>\
         <text x='4' y='28' font-family='UDEV Gothic' font-size='20'>{text}</text></svg>"
    )
}

/// 既定の選び方（すべての字体から毎回探す）で描いた画像。
fn plain(svg: &str) -> tiny_skia::Pixmap {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    fonts.load_font_data(FONT.to_vec());
    let options = usvg::Options {
        fontdb: std::sync::Arc::new(fonts),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).unwrap();
    let mut image = tiny_skia::Pixmap::new(240, 240).unwrap();
    let scale = 240. / tree.size().width();
    let transform = tiny_skia::Transform::from_scale(scale, scale)
        .post_translate(0., (240. - tree.size().height() * scale) / 2.);
    resvg::render(&tree, transform, &mut image.as_mut());
    image
}

#[test]
fn remembered_fallback_fonts_draw_like_the_default_choice() {
    let renderer = Renderer::new(Some(FONT));
    // 同じ文字を何度も・別の文字と組み合わせて描く（2 回目からは覚えた字体を使う）
    for text in ["処理 ✅ ⭐", "完了 ✅", "♻ 再利用 ✔", "処理 ✅ ⭐", "abc"] {
        let svg = svg(text);
        let remembered = renderer.thumbnail(&svg, 240).unwrap();
        assert!(
            remembered.data() == plain(&svg).data(),
            "{text}: drawn differently from the default fallback"
        );
    }
}
