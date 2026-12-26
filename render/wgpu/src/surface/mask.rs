use enum_map::Enum;
use ruffle_render::matrix::Matrix;
use swf::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum MaskMode {
    NoMask,
    DrawMaskStencil,
    DrawMaskedContent,
    ClearMaskStencil,
}

/// How the contents of a mask are limited to its shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskType {
    Stencil,

    /// For rectangles, which are common since text fields and scroll areas use them. This doesn't
    /// have to draw anything, and works across render passes.
    Scissor,
}

/// What is known so far about a mask that is being drawn.
#[derive(Debug, Clone, Copy)]
pub enum PendingMask {
    Empty,
    Rectangle(Color, Matrix),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskState {
    pub mode: MaskMode,
    pub count: u32,
}

impl MaskState {
    pub fn empty() -> Self {
        MaskState {
            mode: MaskMode::NoMask,
            count: 0,
        }
    }

    pub fn stencil_reference(self) -> Option<u32> {
        match self.mode {
            MaskMode::NoMask => None,
            MaskMode::DrawMaskStencil => Some(self.count - 1),
            MaskMode::DrawMaskedContent => Some(self.count),
            MaskMode::ClearMaskStencil => Some(self.count),
        }
    }

    pub fn push_mask(&mut self) {
        debug_assert!(self.mode == MaskMode::NoMask || self.mode == MaskMode::DrawMaskedContent);
        self.count += 1;
        self.mode = MaskMode::DrawMaskStencil;
    }

    pub fn activate_mask(&mut self) {
        debug_assert!(self.count > 0 && self.mode == MaskMode::DrawMaskStencil);
        self.mode = MaskMode::DrawMaskedContent;
    }

    pub fn deactivate_mask(&mut self) {
        debug_assert!(self.count > 0 && self.mode == MaskMode::DrawMaskedContent);
        self.mode = MaskMode::ClearMaskStencil;
    }

    pub fn pop_mask(&mut self) {
        debug_assert!(self.count > 0 && self.mode == MaskMode::ClearMaskStencil);
        self.count -= 1;
        if self.count == 0 {
            self.mode = MaskMode::NoMask;
        } else {
            self.mode = MaskMode::DrawMaskedContent;
        };
    }
}
