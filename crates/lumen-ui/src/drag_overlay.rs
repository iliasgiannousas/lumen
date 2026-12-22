use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DragOverlayState {
    pub hovered_paths: Vec<PathBuf>,
}

impl DragOverlayState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        !self.hovered_paths.is_empty()
    }

    pub fn push_hovered(&mut self, path: PathBuf) {
        if !self.hovered_paths.contains(&path) {
            self.hovered_paths.push(path);
        }
    }

    pub fn clear(&mut self) {
        self.hovered_paths.clear();
    }

    pub fn label(&self) -> String {
        let count = self.hovered_paths.len();
        if count <= 1 {
            "Drop to open file or folder".to_string()
        } else {
            format!("Drop {count} items to open")
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragOverlayLayout {
    pub veil_rect_px: [f32; 4],
    pub border_top_px: [f32; 4],
    pub border_bottom_px: [f32; 4],
    pub border_left_px: [f32; 4],
    pub border_right_px: [f32; 4],
    pub pill_rect_px: [f32; 4],
    pub pill_border_px: [f32; 4],
    pub label_origin_px: [f32; 2],
    pub label_max_w_px: f32,
}

impl DragOverlayLayout {
    pub fn compute(viewport_w_px: f32, viewport_h_px: f32, scale_factor: f32) -> Self {
        let sf = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let inset = (16.0 * sf).round();
        let thickness = (2.0 * sf).max(2.0).round();

        let inner_x = inset;
        let inner_y = inset;
        let inner_w = (viewport_w_px - inset * 2.0).max(thickness * 2.0);
        let inner_h = (viewport_h_px - inset * 2.0).max(thickness * 2.0);

        let pill_w = (360.0 * sf).min((inner_w - 32.0 * sf).max(180.0));
        let pill_h = (48.0 * sf).round();
        let pill_x = ((viewport_w_px - pill_w) * 0.5).max(0.0).round();
        let pill_y = ((viewport_h_px - pill_h) * 0.5).max(0.0).round();
        let pill_border = 1.0_f32.max(sf.round());
        let label_pad_x = 18.0 * sf;

        Self {
            veil_rect_px: [0.0, 0.0, viewport_w_px, viewport_h_px],
            border_top_px: [inner_x, inner_y, inner_w, thickness],
            border_bottom_px: [
                inner_x,
                inner_y + inner_h - thickness,
                inner_w,
                thickness,
            ],
            border_left_px: [inner_x, inner_y, thickness, inner_h],
            border_right_px: [
                inner_x + inner_w - thickness,
                inner_y,
                thickness,
                inner_h,
            ],
            pill_border_px: [
                pill_x - pill_border,
                pill_y - pill_border,
                pill_w + pill_border * 2.0,
                pill_h + pill_border * 2.0,
            ],
            pill_rect_px: [pill_x, pill_y, pill_w, pill_h],
            label_origin_px: [pill_x + label_pad_x, pill_y + (pill_h - 20.0 * sf) * 0.5],
            label_max_w_px: (pill_w - label_pad_x * 2.0).max(80.0),
        }
    }
}
