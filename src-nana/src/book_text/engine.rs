//! 排字用的引擎：阅读页自己有一份，不和界面抢锁，书里带的字体也只登记在这一份里。

use std::sync::{Arc, Mutex, OnceLock};

use nana_ui::nana_text::font::{FaceDescriptor, FontSystem, font_blob};
use nana_ui::nana_text::{NativeTextEngine, SharedTextEngine, lock_text_engine};

use super::{Contents, Typeface};

/// 书里的字体最多留几本的，多了丢掉最早的。
const FONTS: usize = 4;
/// 宋体和黑体各找哪几种，排在前面的先用。
const SERIF: &str =
    "\"Noto Serif CJK SC\", \"Source Han Serif SC\", \"Songti SC\", SimSun, NSimSun, serif";
const SANS: &str = "\"Noto Sans CJK SC\", \"Source Han Sans SC\", \"PingFang SC\", \"Microsoft YaHei\", \
     SimHei, sans-serif";
pub(super) const MONO: &str = "Consolas, \"Noto Sans Mono CJK SC\", NSimSun, monospace";

pub(super) fn engine() -> SharedTextEngine {
    static ENGINE: OnceLock<SharedTextEngine> = OnceLock::new();
    let shared = ENGINE.get_or_init(|| {
        let fonts = FontSystem::with_system_fonts();
        Arc::new(Mutex::new(NativeTextEngine::new(fonts)))
    });
    shared.clone()
}

/// 这本书用这种字体时的字体名，前面的没有就用后面的。
pub(super) fn family(contents: &Contents, face: Typeface) -> Arc<str> {
    match face {
        Typeface::Sans => Arc::from(SANS),
        Typeface::Own if registered(contents) => {
            Arc::from(format!("{}, {SERIF}", own_name(contents.id)))
        }
        Typeface::Serif | Typeface::Own => Arc::from(SERIF),
    }
}

fn own_name(id: u64) -> String {
    format!("momobako-book-{id}")
}

/// 登记书里带的字体，登记过的不再登记。返回能不能用。
fn registered(contents: &Contents) -> bool {
    use nana_ui::nana_text::FontSourceId;
    /// 哪一本的字体登记成了哪一份，读不懂的也记着，免得再试。
    static KNOWN: Mutex<Vec<(u64, Option<FontSourceId>)>> = Mutex::new(Vec::new());
    let Some(bytes) = &contents.font else {
        return false;
    };
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, source)) = known.iter().find(|(id, _)| *id == contents.id) {
        return source.is_some();
    }
    let shared = engine();
    let mut engine = lock_text_engine(&shared);
    let fonts = engine.fonts_mut();
    if known.len() >= FONTS
        && let (_, Some(old)) = known.remove(0)
        && let Err(error) = fonts.unregister(old)
    {
        eprintln!("Nana 上一本书的字体卸不掉：{error:?}");
    }
    let name = FaceDescriptor::family(&own_name(contents.id));
    let source = match fonts.register_bytes(font_blob(bytes.as_ref().clone()), &name) {
        Ok(registration) => Some(registration.source),
        Err(error) => {
            eprintln!("Nana 书里的字体用不了，换成宋体：{error:?}");
            None
        }
    };
    known.push((contents.id, source));
    source.is_some()
}
