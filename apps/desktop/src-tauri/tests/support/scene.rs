//! A memory-only fixed drawing. No HWND, desktop capture or file input.
use windows::{
    Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Gdi::*,
    },
    core::w,
};

pub const SIZE: (usize, usize) = (1280, 800);
pub const BLUE: (i32, i32) = (314, 434);
pub const PLUS: (i32, i32) = (762, 25);

fn rgb(hex: u32) -> COLORREF {
    COLORREF((hex & 0xff) << 16 | (hex & 0xff00) | (hex >> 16 & 0xff))
}

pub fn browser(clicked: bool) -> Vec<u8> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        assert!(!dc.is_invalid());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIZE.0 as i32,
                biHeight: -(SIZE.1 as i32),
                biBitCount: 32,
                biPlanes: 1,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(dc, dib.into());
        let rect = |left, top, right, bottom, hex| {
            let brush = CreateSolidBrush(rgb(hex));
            assert_ne!(
                FillRect(
                    dc,
                    &RECT {
                        left,
                        top,
                        right,
                        bottom
                    },
                    brush
                ),
                0
            );
            let _ = DeleteObject(brush.into());
        };
        let label = |x, y, height: i32, weight, color, s: &str| {
            let font = CreateFontW(
                -height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Microsoft YaHei UI"),
            );
            let before = SelectObject(dc, font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, rgb(color));
            assert!(TextOutW(dc, x, y, &s.encode_utf16().collect::<Vec<_>>()).as_bool());
            SelectObject(dc, before);
            let _ = DeleteObject(font.into());
        };
        rect(0, 0, 1280, 800, 0xf0f6f5);
        rect(0, 0, 1280, 50, 0xdde6f4);
        rect(0, 50, 1280, 102, 0xffffff);
        for (i, text) in ["工作日历", "本地笔记", "Flowdive 离线练习"]
            .into_iter()
            .enumerate()
        {
            let left = 12 + i as i32 * 243;
            if i == 2 {
                rect(left, 4, left + 236, 50, 0xffffff);
            }
            rect(left + 11, 17, left + 27, 33, 0x11816d);
            label(left + 36, 14, 16, 400, 0x202f42, text);
            label(left + 208, 9, 21, 400, 0x415466, "×");
        }
        rect(746, 9, 778, 41, 0xdde6f4);
        rect(754, 24, 771, 26, 0x182531);
        rect(761, 17, 763, 34, 0x182531);
        label(1139, 10, 20, 400, 0x313e49, "−        □        ×");
        label(17, 58, 20, 400, 0x334758, "←    →    ↻");
        rect(143, 57, 1190, 94, 0xedf2f9);
        label(
            163,
            63,
            16,
            400,
            0x304657,
            "本地文件     /     practice.html",
        );
        label(1230, 55, 22, 700, 0x334758, "⋮");
        label(210, 154, 19, 650, 0x08735f, "Flowdive      离线练习");
        label(210, 198, 32, 700, 0x14323a, "试试点击和中文输入");
        rect(208, 281, 1072, 603, 0xffffff);
        label(240, 305, 17, 600, 0x23404b, "练习姓名");
        rect(240, 341, 1040, 389, 0xc3d4d6);
        rect(242, 343, 1038, 387, 0xffffff);
        label(256, 352, 17, 400, 0x6d7b88, "在这里输入姓名");
        rect(240, 406, 388, 462, 0x1261df);
        label(274, 420, 20, 700, 0xffffff, "蓝色按钮");
        rect(406, 406, 554, 462, 0xffefdb);
        label(440, 420, 20, 700, 0xa94906, "模拟发送");
        rect(942, 406, 1040, 462, 0xeaf0f1);
        label(971, 420, 20, 700, 0x14323a, "重置");
        rect(240, 495, 1040, 497, 0xdbe9e6);
        label(
            240,
            524,
            22,
            600,
            0x09634b,
            if clicked {
                "已点击蓝色按钮 1 次"
            } else {
                "已点击蓝色按钮 0 次"
            },
        );
        label(208, 638, 17, 400, 0x4e6464, "仅供本地测试。不会提交数据。");
        let _ = GdiFlush();
        let data = std::slice::from_raw_parts(bits.cast::<u8>(), SIZE.0 * SIZE.1 * 4);
        let raster = data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|v| [v[2], v[1], v[0]])
            .collect();
        SelectObject(dc, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(dc);
        raster
    }
}
