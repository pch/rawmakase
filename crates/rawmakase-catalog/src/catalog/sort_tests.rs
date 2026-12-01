//! The Library's sort orders (see `sort`).

/// Lightroom Classic 15.6's sortType for each order RAWmakase has
/// (measured, #998), both ways.
#[test]
fn orders_read_and_write_lightroom_sort_types() {
    use super::Sort;
    for (sort, stored) in [
        (Sort::CaptureTime, "captureTime"),
        (Sort::AddedOrder, "addedOrder"),
        (Sort::EditTime, "touchTime"),
        (Sort::Rating, "rating"),
        (Sort::Pick, "pick"),
        (Sort::LabelColor, "labelColor"),
        (Sort::LabelText, "colorLabels"),
        (Sort::FileName, "fileName"),
        (Sort::Extension, "extension"),
        (Sort::AspectRatio, "aspectRatioCache"),
        (Sort::Custom, "positionInCollection"),
    ] {
        assert_eq!(sort.lightroom(), stored);
        assert_eq!(Sort::from_lightroom(stored), Some(sort));
    }
    // Lightroom's orders RAWmakase hasn't.
    assert_eq!(Sort::from_lightroom("touchCount"), None);
    assert_eq!(super::lightroom_direction(true), "descending");
}

use super::*;

#[test]
fn file_names_sort_as_people_read_them() {
    assert_eq!(natural("Ärger.jpg", "ärger.jpg"), Ordering::Equal);
    assert_eq!(natural("Øst.jpg", "zebra.jpg"), Ordering::Greater);
    let mut names = [
        "img_10.jpg",
        "IMG_9.jpg",
        "img_010b.jpg",
        "a.jpg",
        "IMG_9.jpg",
    ];
    names.sort_by(|a, b| natural(a, b));
    assert_eq!(
        names,
        [
            "a.jpg",
            "IMG_9.jpg",
            "IMG_9.jpg",
            "img_10.jpg",
            "img_010b.jpg"
        ]
    );
}

#[test]
fn labels_sort_in_lightrooms_colour_order() {
    let mut labels = ["", "Purple", "Client", "Red", "Green"];
    labels.sort_by_key(|l| label_rank(l));
    assert_eq!(labels, ["Red", "Green", "Purple", "Client", ""]);
}
