//! Imports every page file needs.

pub(crate) use crate::layout::*;
pub(crate) use crate::ui::{self, DIM, GRAY, GREEN, ORANGE, RED, accent_color, bold, fade, fill, font};
pub(crate) use crate::widgets::*;
// the pages were written against egui's painter, so `gui` keeps that name
pub(crate) use crate::gui::{self as egui, Align2, Color32, Key, Modifiers, Rect, Response, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};
pub(crate) use std::time::{Duration, Instant};
