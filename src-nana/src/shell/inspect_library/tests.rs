//! PDF 和文件大小的测试。

use super::*;

#[test]
fn ready_pdf_status_counts_pages_instead_of_the_flipper() {
    assert_eq!(ready_page_label(1), "1 页 PDF");
    assert_eq!(ready_page_label(3), "3 页 PDF");
}

#[test]
fn original_size_formats_bytes_and_rejects_bad_numbers() {
    assert_eq!(format_original_size(None), "未记录");
    assert_eq!(format_original_size(Some(1536.0)), "1.5 KB");
    assert_eq!(format_original_size(Some(500.0)), "500 B");
    assert_eq!(format_original_size(Some(f64::NAN)), "未记录");
}
