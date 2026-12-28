//! 文字图层的排版数据：一段像 PDF 语法的文字，字体名和每段字用哪个字体写在里面。

use serde_json::{Map, Value};

/// 最多套几层。
const MAX_DEPTH: usize = 48;

/// 读成一份 JSON。读不下去的地方停住，前面读到的照用。
pub fn parse(bytes: &[u8]) -> Value {
    let mut reader = Reader { bytes, at: 0 };
    reader.value(0).unwrap_or_default()
}

/// 文字里真用到的字体名，照出现的次序。
pub fn fonts(data: &Value) -> Vec<String> {
    let all = data.pointer("/ResourceDict/FontSet");
    let all = all
        .or_else(|| data.pointer("/DocumentResources/FontSet"))
        .and_then(Value::as_array);
    let runs = data.pointer("/EngineDict/StyleRun/RunArray");
    let mut names = Vec::<String>::new();
    for run in runs.and_then(Value::as_array).into_iter().flatten() {
        let index = run.pointer("/StyleSheet/StyleSheetData/Font");
        // 没写字体的那段用默认的第一个。
        let index = index.and_then(Value::as_u64).unwrap_or(0);
        let font = all.and_then(|all| all.get(index as usize));
        let name = font.and_then(|font| font.get("Name")?.as_str());
        if let Some(name) = name.filter(|name| !names.iter().any(|known| known == name)) {
            names.push(name.to_string());
        }
    }
    names
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
        self.bytes.get(self.at).copied()
    }

    /// 到下一个分隔的地方为止的一个词。
    fn word(&mut self) -> String {
        let from = self.at;
        while self.bytes.get(self.at).is_some_and(|byte| {
            !byte.is_ascii_whitespace() && !matches!(byte, b'/' | b'[' | b']' | b'<' | b'>' | b'(')
        }) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.bytes[from..self.at]).into_owned()
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            b'<' => {
                self.at += 2;
                let mut map = Map::new();
                loop {
                    match self.peek() {
                        Some(b'/') => {
                            self.at += 1;
                            let key = self.word();
                            let Some(value) = self.value(depth + 1) else {
                                break;
                            };
                            map.insert(key, value);
                        }
                        Some(b'>') => {
                            self.at += 2;
                            break;
                        }
                        _ => break,
                    }
                }
                Some(Value::Object(map))
            }
            b'[' => {
                self.at += 1;
                let mut list = Vec::new();
                while self.peek().is_some_and(|byte| byte != b']') {
                    let Some(value) = self.value(depth + 1) else {
                        break;
                    };
                    list.push(value);
                }
                self.at += 1;
                Some(Value::Array(list))
            }
            b'(' => {
                self.at += 1;
                Some(Value::String(self.text()))
            }
            b'/' => {
                self.at += 1;
                Some(Value::String(self.word()))
            }
            _ => {
                let word = self.word();
                if word.is_empty() {
                    return None;
                }
                let number = word.parse::<u64>().ok().map(Value::from);
                let number = number.or_else(|| word.parse::<f64>().ok().map(Value::from));
                Some(number.unwrap_or(match word.as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ => Value::Null,
                }))
            }
        }
    }

    /// 括号里的文字，开头有标记的是 UTF-16，括号和反斜杠前面加了反斜杠。
    fn text(&mut self) -> String {
        let mut text = Vec::new();
        while let Some(&byte) = self.bytes.get(self.at) {
            self.at += 1;
            match byte {
                b')' => break,
                b'\\' => {
                    text.extend(self.bytes.get(self.at));
                    self.at += 1;
                }
                _ => text.push(byte),
            }
        }
        match text.strip_prefix(&[0xfe, 0xff]) {
            Some(units) => encoding_rs::UTF_16BE
                .decode_without_bom_handling(units)
                .0
                .into_owned(),
            None => String::from_utf8_lossy(&text).into_owned(),
        }
    }
}
