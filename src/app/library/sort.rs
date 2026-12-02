//! The grid's and filmstrip's sort orders, which the catalog owns
//! ([`crate::catalog::sort`]), with the names the sort menu gives them.
pub(super) use crate::catalog::sort::{Keys, Sort, lightroom_direction, natural};

/// The order's name in the sort menu, as Lightroom names it.
pub(super) fn name(sort: Sort) -> &'static str {
    match sort {
        Sort::CaptureTime => "Capture Time",
        Sort::AddedOrder => "Added Order",
        Sort::EditTime => "Edit Time",
        Sort::Rating => "Rating",
        Sort::Pick => "Pick",
        Sort::LabelColor => "Label Color",
        Sort::LabelText => "Label Text",
        Sort::FileName => "File Name",
        Sort::Extension => "File Extension",
        Sort::AspectRatio => "Aspect Ratio",
        Sort::Custom => "Custom Order",
    }
}
