//! 标注数据结构。

/// 标注工具类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Rectangle,
    Arrow,
    Text,
    Mosaic,
}

/// 一个标注。
#[derive(Debug, Clone)]
pub enum Annotation {
    Rectangle {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        color: u32, // 0xRRGGBB
        thickness: i32,
    },
    Arrow {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        color: u32,
        thickness: i32,
    },
    Text {
        x: i32,
        y: i32,
        content: String,
        color: u32,
        font_size: i32,
    },
    Mosaic {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        block_size: i32,
    },
}
