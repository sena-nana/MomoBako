//! Windows 上选一块屏幕：把虚拟桌面抄进内存，盖一扇铺满所有显示器的窗口，在上面画压暗的画面、选区和一条字。
//!
//! 窗口和它的消息循环都在调用的线程上，选完或者按 Esc、右键就收起来。画面是按下快捷键那一刻的，
//! 盖上来的窗口不会被截进去。

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CAPTUREBLT, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, FillRect, GdiFlush, GetDC,
    GetDeviceCaps, GetTextExtentPoint32W, HBITMAP, HDC, HGDIOBJ, InvalidateRect, LOGPIXELSX,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT, TextOutW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_CROSS, LoadCursorW, MSG, PostQuitMessage,
    RegisterClassW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_SHOW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
    WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCCREATE, WM_PAINT, WM_RBUTTONDOWN, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::{Area, cut};

/// 按 96 DPI 写的尺寸：选区白边、那条字离选区多远、字号、内边距、几段字之间。
const EDGE: i32 = 2;
const GAP: i32 = 14;
const FONT: i32 = 13;
const PADDING: (i32, i32) = (14, 10);
const BETWEEN: i32 = 14;
/// 压暗：盖一层 55% 的 `#0c0e14`。
const VEIL: ([u32; 3], u32) = ([0x14, 0x0e, 0x0c], 55);

const CLASS: PCWSTR = w!("MomoBakoScreenshot");

/// 一块内存里的画面，32 位，从上往下。
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    bits: *mut u8,
    length: usize,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Result<Self, String> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // 负的是从上往下排。
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `info` 描述的大小和位数有效，系统把位图内存的地址写进 `bits`；失败时马上还回设备上下文。
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("建不出内存画布".into());
            }
            let made = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            let bitmap = match made {
                Ok(bitmap) => bitmap,
                Err(error) => {
                    let _ = DeleteDC(dc);
                    return Err(format!("装不下整个屏幕：{error}"));
                }
            };
            Ok(Self {
                dc,
                bitmap,
                before: SelectObject(dc, bitmap.into()),
                bits: bits.cast(),
                length: width as usize * height as usize * 4,
            })
        }
    }

    fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: `bits` 是这张位图自己的内存，大小就是 `length`，和 `self` 一样长寿；先等 GDI 画完。
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.length)
        }
    }

    fn copy_from(&self, from: HDC, area: Area) {
        // SAFETY: 两个设备上下文都还在，区域由调用方保证在画面里，越界的部分系统自己截掉。
        let copied = unsafe {
            BitBlt(
                self.dc,
                area.left,
                area.top,
                area.width(),
                area.height(),
                Some(from),
                area.left,
                area.top,
                SRCCOPY,
            )
        };
        if let Err(error) = copied {
            eprintln!("Nana 截屏的画面没画上：{error}");
        }
    }

    fn fill(&self, area: Area, color: COLORREF) {
        // SAFETY: 画刷用完就删，设备上下文是自己的。
        unsafe {
            let brush = CreateSolidBrush(color);
            FillRect(self.dc, &rect(area), brush);
            let _ = DeleteObject(brush.into());
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: 都是 `new` 里建的，只在这里还一次。
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn rect(area: Area) -> windows::Win32::Foundation::RECT {
    windows::Win32::Foundation::RECT {
        left: area.left,
        top: area.top,
        right: area.right,
        bottom: area.bottom,
    }
}

const fn rgb(red: u32, green: u32, blue: u32) -> COLORREF {
    COLORREF(red | green << 8 | blue << 16)
}

/// 正在选的一次。
struct Shot {
    size: (i32, i32),
    /// 原样的、压暗的和正要画到窗口上的。
    clear: Canvas,
    dim: Canvas,
    shown: Canvas,
    /// 相对 96 DPI 放大几倍，写成百分数。
    scale: i32,
    folder: String,
    from: Option<(i32, i32)>,
    now: (i32, i32),
    chosen: Option<Area>,
}

impl Shot {
    fn area(&self) -> Option<Area> {
        Area::dragged(self.from?, self.now, self.size)
    }

    fn px(&self, value: i32) -> i32 {
        value * self.scale / 100
    }

    fn whole(&self) -> Area {
        Area {
            left: 0,
            top: 0,
            right: self.size.0,
            bottom: self.size.1,
        }
    }

    /// 压暗的底，选区露出原样，四周一圈白边，下面一条字。
    fn draw(&self) {
        self.shown.copy_from(self.dim.dc, self.whole());
        let area = self.area();
        if let Some(area) = area {
            let edge = self.px(EDGE);
            let around = Area {
                left: area.left - edge,
                top: area.top - edge,
                right: area.right + edge,
                bottom: area.bottom + edge,
            };
            self.shown.fill(around, rgb(255, 255, 255));
            self.shown.copy_from(self.clear.dc, area);
        }
        self.caption(area);
    }

    /// 那条字：「520 × 380，松手就收进 截屏  Esc 不截了」，文件夹名字粗一点、带下划线。
    fn caption(&self, area: Option<Area>) {
        let lead = match area {
            Some(area) => format!("{} × {}，松手就收进", area.width(), area.height()),
            None => "按住拖出一块，收进".into(),
        };
        let white = rgb(255, 255, 255);
        let words = [
            (lead, false, white),
            (self.folder.clone(), true, white),
            ("Esc 不截了".to_string(), false, rgb(0xc9, 0xce, 0xdb)),
        ];
        // SAFETY: 字体选进自己的画布，画完换回原来的再删；文字指针只在调用期间用。
        unsafe {
            let font = |strong: bool| {
                CreateFontW(
                    -self.px(FONT),
                    0,
                    0,
                    0,
                    if strong { 600 } else { 400 },
                    0,
                    u32::from(strong),
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    0,
                    w!("Microsoft YaHei UI"),
                )
            };
            let dc = self.shown.dc;
            let fonts = [font(false), font(true)];
            let before = SelectObject(dc, fonts[0].into());
            let measured = words.map(|(text, strong, color)| {
                let text = text.encode_utf16().collect::<Vec<_>>();
                let mut size = SIZE::default();
                SelectObject(dc, fonts[usize::from(strong)].into());
                let _ = GetTextExtentPoint32W(dc, &text, &mut size);
                (text, strong, color, size)
            });
            let (pad_x, pad_y) = (self.px(PADDING.0), self.px(PADDING.1));
            let between = self.px(BETWEEN);
            let wide = measured.iter().map(|(.., size)| size.cx).sum::<i32>();
            let high = measured.iter().map(|(.., size)| size.cy).max();
            let size = (
                wide + between * 2 + pad_x * 2,
                high.unwrap_or_default() + pad_y * 2,
            );
            // 还没拖时跟在指针旁边。
            let beside = Area {
                left: self.now.0,
                top: self.now.1,
                right: self.now.0,
                bottom: self.now.1,
            };
            let area = area.unwrap_or(beside);
            let (x, y) = area.caption(size, self.px(GAP), self.size);
            let ground = Area {
                left: x,
                top: y,
                right: x + size.0,
                bottom: y + size.1,
            };
            self.shown.fill(ground, rgb(20, 22, 28));
            SetBkMode(dc, TRANSPARENT);
            let mut at = x + pad_x;
            for (text, strong, color, size) in &measured {
                SelectObject(dc, fonts[usize::from(*strong)].into());
                SetTextColor(dc, *color);
                let _ = TextOutW(dc, at, y + pad_y, text);
                at += size.cx + between;
            }
            SelectObject(dc, before);
            for font in fonts {
                let _ = DeleteObject(font.into());
            }
        }
    }
}

/// 见 [`super::take`]。
pub(super) fn take(folder: &str) -> Result<Option<Vec<u8>>, String> {
    // SAFETY: 只读系统指标。
    let (left, top, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if width <= 0 || height <= 0 {
        return Err("读不到屏幕有多大".into());
    }
    let mut clear = Canvas::new(width, height)?;
    let mut dim = Canvas::new(width, height)?;
    let shown = Canvas::new(width, height)?;
    // SAFETY: 屏幕的设备上下文取了就还；抄进自己的画布，大小一致。
    let scale = unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("拿不到屏幕画面".into());
        }
        let copied = BitBlt(
            clear.dc,
            0,
            0,
            width,
            height,
            Some(screen),
            left,
            top,
            SRCCOPY | CAPTUREBLT,
        );
        let dots = GetDeviceCaps(Some(screen), LOGPIXELSX);
        ReleaseDC(None, screen);
        copied.map_err(|error| format!("拿不到屏幕画面：{error}"))?;
        dots.max(96) * 100 / 96
    };
    let pairs = dim.pixels().chunks_exact_mut(4);
    for (dim, clear) in pairs.zip(clear.pixels().chunks_exact(4)) {
        for channel in 0..3 {
            let (veil, strength) = (VEIL.0[channel], VEIL.1);
            let mixed = u32::from(clear[channel]) * (100 - strength) + veil * strength;
            dim[channel] = (mixed / 100) as u8;
        }
    }
    let mut shot = Box::new(Shot {
        size: (width, height),
        clear,
        dim,
        shown,
        scale,
        folder: folder.to_string(),
        from: None,
        now: (width / 2, height / 2),
        chosen: None,
    });
    ask(&mut shot, (left, top))?;
    let Some(area) = shot.chosen else {
        return Ok(None);
    };
    cut(shot.clear.pixels(), width, area).map(Some)
}

/// 盖上窗口，等用户选完。
fn ask(shot: &mut Shot, (left, top): (i32, i32)) -> Result<(), String> {
    // SAFETY: 窗口过程只在这个线程、窗口还在的时候用 `shot`；`GetMessageW` 收到退出消息时窗口已经销毁。
    unsafe {
        let module = GetModuleHandleW(None).map_err(|error| error.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_CROSS).map_err(|error| error.to_string())?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // 第二次起已经登记过，会说重名，不用管；真登记不上时下一步建不出窗口。
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0),
            CLASS,
            w!("MomoBako"),
            WS_POPUP,
            left,
            top,
            shot.size.0,
            shot.size.1,
            None,
            None,
            Some(module.into()),
            Some((shot as *mut Shot).cast()),
        )
        .map_err(|error| format!("盖不上选区的窗口：{error}"))?;
        let _ = ShowWindow(window, SW_SHOW);
        if !SetForegroundWindow(window).as_bool() {
            eprintln!("Nana 选区的窗口没拿到焦点，按 Esc 可能不管用，右键一样能取消");
        }
        let _ = SetFocus(Some(window));
        let mut message = MSG::default();
        loop {
            match GetMessageW(&mut message, None, 0, 0).0 {
                0 => return Ok(()),
                -1 => {
                    let _ = DestroyWindow(window);
                    return Err("选区的窗口收不到消息".into());
                }
                _ => {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    }
}

/// 鼠标消息带的坐标，相对窗口左上角。
fn point(place: LPARAM) -> (i32, i32) {
    let half = |bits: isize| i32::from(bits as u16 as i16);
    (half(place.0), half(place.0 >> 16))
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    word: WPARAM,
    long: LPARAM,
) -> LRESULT {
    // SAFETY: 建窗口时把 `Shot` 的地址交进来，见 [`ask`]；它比窗口活得久，消息都在同一个线程上。
    unsafe {
        if message == WM_NCCREATE {
            let made = &*(long.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, made.lpCreateParams as isize);
        }
        let shot = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Shot;
        let Some(shot) = shot.as_mut() else {
            return DefWindowProcW(window, message, word, long);
        };
        let redraw = || {
            let _ = InvalidateRect(Some(window), None, false);
        };
        match message {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                shot.draw();
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                let (width, height) = shot.size;
                if let Err(error) =
                    BitBlt(dc, 0, 0, width, height, Some(shot.shown.dc), 0, 0, SRCCOPY)
                {
                    eprintln!("Nana 选区没画出来：{error}");
                }
                let _ = EndPaint(window, &paint);
            }
            WM_LBUTTONDOWN => {
                SetCapture(window);
                shot.now = point(long);
                shot.from = Some(shot.now);
                redraw();
            }
            WM_MOUSEMOVE => {
                shot.now = point(long);
                redraw();
            }
            WM_LBUTTONUP => {
                shot.now = point(long);
                shot.chosen = shot.area();
                shot.from = None;
                let _ = ReleaseCapture();
                if shot.chosen.is_some() {
                    let _ = DestroyWindow(window);
                } else {
                    redraw();
                }
            }
            WM_KEYDOWN if word.0 == usize::from(VK_ESCAPE.0) => {
                let _ = DestroyWindow(window);
            }
            WM_RBUTTONDOWN | WM_CLOSE => {
                let _ = DestroyWindow(window);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(window, message, word, long),
        }
        LRESULT(0)
    }
}
