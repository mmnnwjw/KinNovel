//! Integration tests for kn-render's text engine.
//!
//! These rely on fonts available on the host rather than anything copyrighted/committed:
//! - System CJK fonts (Windows: simhei.ttf / msyh.ttc) for font-chain/fallback behavior.
//! Any test whose font is missing on this host is skipped (prints a notice, does not fail).

use kn_render::{FontStore, GlyphCache, TextStyle};
use std::path::{Path, PathBuf};

fn find_system_cjk_font() -> Option<PathBuf> {
    for candidate in [
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/msyh.ttf",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[test]
fn reader_weight_changes_ink_without_changing_advance_or_cache() {
    use kn_render::{Bitmap, Synth};
    let mut fonts = FontStore::new();
    let font = fonts.load_bytes(app_font("KinNovelSymbols.ttf")).unwrap();
    let style = TextStyle { fonts: &[font], size_px: 48.0 };
    let mut cache = GlyphCache::new(1 << 20);
    for (background, foreground) in [(255, 0), (0, 255)] {
        for bold in [false, true] {
            let mut previous = 0;
            let mut expected_width = None;
            let mut original = None;
            for weight in -4..=4 {
                let mut frame = Bitmap::new(240, 90, background);
                let width = cache.draw_text_synth(&fonts, &mut frame, 10.0, 60.0, "♡→", &style, foreground, Synth { bold, weight, ..Synth::default() });
                if let Some(w) = expected_width { assert_eq!(width, w); } else { expected_width = Some(width); }
                let ink: u64 = frame.data().iter().map(|&p| p.abs_diff(background) as u64).sum();
                assert!(ink > previous, "weight={weight}, bold={bold}, ink={ink}, previous={previous}");
                previous = ink;
                if weight == 0 { original = Some(frame); }
            }
            let mut frame = Bitmap::new(240, 90, background);
            cache.draw_text_synth(&fonts, &mut frame, 10.0, 60.0, "♡→", &style, foreground, Synth { bold, ..Synth::default() });
            assert_eq!(frame.data(), original.unwrap().data());
        }
    }
}

macro_rules! skip_if_missing {
    ($opt:expr, $msg:expr) => {
        match $opt {
            Some(v) => v,
            None => {
                eprintln!("skipping: {}", $msg);
                return;
            }
        }
    };
}

#[test]
fn has_char_and_pick_font_fallback_order() {
    let font_path = skip_if_missing!(find_system_cjk_font(), "no system CJK font on this host");
    let mut store = FontStore::new();
    let font = store.load_file(&font_path).expect("load system font");

    // ASCII letter and a common Han character should both be present in a CJK system font.
    assert!(store.has_char(font, 'A'));
    assert!(store.has_char(font, '的'));

    // Whitespace is always reported available (mirrors reader.py's glyph_available()).
    assert!(store.has_char(font, ' '));

    // Single-font chain: pick_font must return that font regardless of coverage.
    let chain = [font];
    assert_eq!(store.pick_font(&chain, '的'), font);
    // Even for an exotic codepoint unlikely to be in the font, a single-element chain
    // still falls back to "the last font in the chain", i.e. itself.
    assert_eq!(store.pick_font(&chain, '\u{1F600}'), font);

    // Two-font chain where both entries are the same font: first-in-chain wins whenever
    // it has the glyph, and the last-in-chain is still used as the final fallback.
    let chain2 = [font, font];
    assert_eq!(store.pick_font(&chain2, '的'), font);
    assert_eq!(store.pick_font(&chain2, '\u{1F600}'), font);
}

#[test]
fn measure_equals_sum_of_advances() {
    let font_path = skip_if_missing!(find_system_cjk_font(), "no system CJK font on this host");
    let mut store = FontStore::new();
    let font = store.load_file(&font_path).expect("load system font");
    let style = TextStyle {
        fonts: &[font],
        size_px: 32.0,
    };
    let text = "AB的字测试";
    let measured = store.measure(text, &style);

    let mut summed = 0.0f32;
    for ch in text.chars() {
        let f = store.pick_font(&style.fonts, ch);
        summed += store.advance(f, ch, style.size_px);
    }
    assert!(
        (measured - summed).abs() < 1e-3,
        "measure()={measured} vs manual sum={summed}"
    );
    assert!(measured > 0.0);
}

#[test]
fn draw_text_width_matches_measure_within_1px() {
    let font_path = skip_if_missing!(find_system_cjk_font(), "no system CJK font on this host");
    let mut store = FontStore::new();
    let font = store.load_file(&font_path).expect("load system font");
    let style = TextStyle {
        fonts: &[font],
        size_px: 28.0,
    };
    let text = "测试Hello世界";
    let measured = store.measure(text, &style);

    let mut cache = GlyphCache::new(4 * 1024 * 1024);
    let mut bitmap = kn_render::Bitmap::new(800, 100, 255);
    let drawn_width = cache.draw_text(&store, &mut bitmap, 2.0, 60.0, text, &style, 0);

    assert!(
        (drawn_width - measured).abs() <= 1.0,
        "draw_text width={drawn_width} vs measure={measured}"
    );
}

#[test]
fn glyph_cache_hit_path_does_not_regrow_bytes() {
    let font_path = skip_if_missing!(find_system_cjk_font(), "no system CJK font on this host");
    let mut store = FontStore::new();
    let font = store.load_file(&font_path).expect("load system font");
    let style = TextStyle {
        fonts: &[font],
        size_px: 40.0,
    };
    let text = "重复的字形缓存命中测试";

    let mut cache = GlyphCache::new(4 * 1024 * 1024);
    let mut bitmap = kn_render::Bitmap::new(1200, 120, 255);

    cache.draw_text(&store, &mut bitmap, 0.0, 80.0, text, &style, 0);
    let bytes_after_first = cache.bytes_used();
    assert!(bytes_after_first > 0, "expected some glyphs to be rasterized");

    // Second draw of the identical text at the identical size must be all cache hits:
    // bytes_used must not grow.
    cache.draw_text(&store, &mut bitmap, 0.0, 80.0, text, &style, 0);
    assert_eq!(cache.bytes_used(), bytes_after_first);
}

#[test]
fn glyph_cache_lru_eviction_by_bytes() {
    let font_path = skip_if_missing!(find_system_cjk_font(), "no system CJK font on this host");
    let mut store = FontStore::new();
    let font = store.load_file(&font_path).expect("load system font");
    let style = TextStyle {
        fonts: &[font],
        size_px: 48.0,
    };
    // Many distinct CJK characters so we rasterize many distinct, sizeable glyphs.
    let text = "的一是在不了有和人这中大为上个国我以要他时来用们生到作地于出就分对成会可主发年动同工也能";

    // A tiny budget: only a few glyphs' worth of coverage bytes should survive.
    let max_bytes = 2000usize;
    let mut cache = GlyphCache::new(max_bytes);
    let mut bitmap = kn_render::Bitmap::new(2000, 200, 255);
    cache.draw_text(&store, &mut bitmap, 0.0, 150.0, text, &style, 0);

    assert!(
        cache.bytes_used() <= max_bytes,
        "bytes_used={} exceeds budget={}",
        cache.bytes_used(),
        max_bytes
    );

    cache.clear();
    assert_eq!(cache.bytes_used(), 0);
}

fn app_font(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../kn-app/data").join(name)).expect("read kn-app font")
}

/// 把已随项目分发的字体放入合法的单字体 TTC, 不依赖主机装了哪款系统字体。
#[test]
fn collection_font_matches_standalone_font() {
    let ttf = app_font("KinNovelSymbols.ttf");
    let mut ttc = b"ttcf\x00\x01\x00\x00\x00\x00\x00\x01\x00\x00\x00\x10".to_vec();
    ttc.extend_from_slice(&ttf);
    let tables = u16::from_be_bytes(ttf[4..6].try_into().unwrap()) as usize;
    // TTC 表记录里的偏移是相对于整个字体集, 而不是内嵌的 SFNT 头。
    for index in 0..tables {
        let offset = 16 + 12 + 16 * index + 8;
        let old = u32::from_be_bytes(ttc[offset..offset + 4].try_into().unwrap());
        ttc[offset..offset + 4].copy_from_slice(&(old + 16).to_be_bytes());
    }
    let mut fonts = FontStore::new();
    let standalone = fonts.load_bytes(ttf).unwrap();
    let collection = fonts.load_bytes(ttc).expect("load first face of TTC");
    let text = "♡♢♤♧";
    let plain = TextStyle { fonts: &[standalone], size_px: 32.0 };
    let packed = TextStyle { fonts: &[collection], size_px: 32.0 };
    assert!(fonts.has_char(collection, '♡'));
    assert_eq!(fonts.measure(text, &plain), fonts.measure(text, &packed));
    let mut glyphs = GlyphCache::new(1024 * 1024);
    assert_eq!(draw(&mut glyphs, &fonts, &plain, text), draw(&mut glyphs, &fonts, &packed, text));
    assert!(fonts.load_bytes(b"ttcf\x00\x01\x00\x00".to_vec()).is_err());
}

fn draw(cache: &mut GlyphCache, store: &FontStore, style: &TextStyle, text: &str) -> Vec<u8> {
    let mut bitmap = kn_render::Bitmap::new(200, 80, 255);
    cache.draw_text(store, &mut bitmap, 4.0, 60.0, text, style, 0);
    (0..80).flat_map(|y| bitmap.row(y)[..200].to_vec()).collect()
}

/// 旧的 chain_key (每个 FontId 8 位) 把 [0] 和 [513, 0] 算成同一个键, 第二条链会沿用第一条链的
/// 字符映射。现在按整条链区分。
#[test]
fn font_chains_with_large_ids_do_not_share_char_mappings() {
    let emoji = app_font("NotoEmoji-subset.ttf");
    let symbols = app_font("KinNovelSymbols.ttf");
    let mut store = FontStore::new();
    let e = store.load_bytes(emoji).unwrap();
    assert_eq!(e.0, 0);
    // 换章时字体加载又卸载, FontId 单调增长
    for _ in 0..512 {
        let id = store.load_bytes(symbols.clone()).unwrap();
        store.unload(id);
    }
    let s = store.load_bytes(symbols).unwrap();
    assert_eq!(s.0, 513);
    let old_key = |chain: &[u32]| chain.iter().fold(chain.len() as u64, |k, &f| (k << 8) ^ f as u64);
    assert_eq!(old_key(&[0]), old_key(&[513, 0]));

    let ch = '♡';
    let a = TextStyle { fonts: &[e], size_px: 40.0 };
    let b = TextStyle { fonts: &[s, e], size_px: 40.0 };
    assert_eq!(store.pick_font(&a.fonts, ch), e);
    assert_eq!(store.pick_font(&b.fonts, ch), s);

    let fresh_b = draw(&mut GlyphCache::new(1 << 20), &store, &b, "♡");
    let mut cache = GlyphCache::new(1 << 20);
    let drawn_a = draw(&mut cache, &store, &a, "♡");
    let drawn_b = draw(&mut cache, &store, &b, "♡");
    assert_ne!(drawn_a, fresh_b, "test fonts must draw the char differently");
    assert_eq!(drawn_b, fresh_b);

    // 卸载后含该字体的链与映射都清掉, 其它链不受影响
    cache.forget_font(s);
    assert_eq!(draw(&mut cache, &store, &a, "♡"), drawn_a);
}

/// 超限时一批淘汰到约 75%, 最近用过的字形留下; 统计计数正确。
#[test]
fn glyph_cache_batch_eviction_keeps_recent_glyphs() {
    let mut store = FontStore::new();
    let font = store.load_bytes(app_font("KinNovelSymbols.ttf")).unwrap();
    let style = TextStyle { fonts: &[font], size_px: 32.0 };
    // 符号字体里有的字符
    let chars: Vec<char> = ('\u{2190}'..='\u{2BFF}').filter(|&c| store.has_char(font, c)).take(200).collect();
    assert!(chars.len() >= 100, "symbol font coverage: {}", chars.len());

    let mut probe = GlyphCache::new(usize::MAX);
    let text: String = chars.iter().collect();
    draw(&mut probe, &store, &style, &text);
    let total = probe.bytes_used();
    let st = probe.stats();
    // 个别字符共用一个字形, 所以第一遍也可能有命中
    assert_eq!((st.misses + st.hits, st.evicted, st.entries as u64), (chars.len() as u64, 0, st.misses));
    draw(&mut probe, &store, &style, &text);
    assert_eq!(probe.stats().hits, st.hits + chars.len() as u64);

    let max = total / 3;
    let mut cache = GlyphCache::new(max);
    for &c in &chars {
        draw(&mut cache, &store, &style, &c.to_string());
        assert!(cache.bytes_used() <= max);
    }
    let st = cache.stats();
    assert!(st.evicted > 0 && st.entries < chars.len());
    assert_eq!(st.entries as u64 + st.evicted, st.misses);
    // 最后画的那个字形一定还在 (再画一次是命中)
    let hits = st.hits;
    draw(&mut cache, &store, &style, &chars.last().unwrap().to_string());
    assert_eq!(cache.stats().hits, hits + 1);
}

#[test]
fn fit_matches_prefix_measurement() {
    let font_path = skip_if_missing!(find_system_cjk_font(), "no system CJK font on this host");
    let mut store = FontStore::new();
    let font = store.load_file(&font_path).unwrap();
    let style = TextStyle { fonts: &[font], size_px: 28.0 };
    for text in ["", "短标题", "这是一个中英文 mixed title", "emoji 👩\u{200d}💻 和符号 ♡", "有空格的 text "] {
        for width in [0.0, 15.0, 70.0, 180.0, 1000.0] {
            let mut expected = text.to_string();
            if store.measure(text, &style) > width {
                loop {
                    expected.pop();
                    let candidate = format!("{expected}…");
                    if expected.is_empty() || store.measure(&candidate, &style) <= width { expected = candidate; break; }
                }
            }
            let (fitted, width_px) = store.fit_width(text, &style, width);
            assert_eq!(fitted, expected, "{text:?}, {width}");
            assert!((width_px - store.measure(&fitted, &style)).abs() < 1e-3, "{fitted:?}");
        }
    }
}
