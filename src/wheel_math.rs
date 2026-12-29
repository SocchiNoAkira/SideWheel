use std::f32::consts::TAU;

pub const DEFAULT_DEADZONE_DIP: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelGeometry {
    pub top_left_x: i32,
    pub top_left_y: i32,
    pub size_px: i32,
    pub center_x: i32,
    pub center_y: i32,
    pub scale: f32,
}

/// Size the wheel in physical pixels, centre it on the cursor and clamp it to
/// the monitor work area. Shared by the UI and tests.
pub fn compute_geometry(
    cursor_x: i32,
    cursor_y: i32,
    diameter_dip: u16,
    dpi: u32,
    work: WorkArea,
) -> WheelGeometry {
    let scale = (dpi.max(48) as f32) / 96.0;
    let size_px = ((diameter_dip as f32) * scale).round().max(120.0) as i32;
    let max_x = (work.right - size_px).max(work.left);
    let max_y = (work.bottom - size_px).max(work.top);
    let top_left_x = (cursor_x - size_px / 2).clamp(work.left, max_x);
    let top_left_y = (cursor_y - size_px / 2).clamp(work.top, max_y);
    WheelGeometry {
        top_left_x,
        top_left_y,
        size_px,
        center_x: top_left_x + size_px / 2,
        center_y: top_left_y + size_px / 2,
        scale,
    }
}

/// Angle measured clockwise from 12 o'clock.
pub fn angle_from_top(dx: f32, dy: f32) -> f32 {
    let angle = dx.atan2(-dy);
    if angle < 0.0 { angle + TAU } else { angle }
}

/// Index of the slice under a pointer given in wheel-window pixels.
/// One-item wheels are always selected; multi-item wheels need the pointer to
/// leave the centre dead zone. Returning to the centre clears the selection.
pub fn select_index(
    pointer_x_px: f32,
    pointer_y_px: f32,
    size_px: f32,
    scale: f32,
    count: usize,
    deadzone_dip: f32,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    if count == 1 {
        return Some(0);
    }
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let center = size_px / (2.0 * scale);
    let dx = pointer_x_px / scale - center;
    let dy = pointer_y_px / scale - center;
    let distance = (dx * dx + dy * dy).sqrt();
    if distance < deadzone_dip {
        return None;
    }
    let angle = angle_from_top(dx, dy);
    let span = TAU / count as f32;
    let index = ((angle + span / 2.0) / span).floor() as usize % count;
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_items_align_to_cardinal_directions() {
        let size = 360.0;
        let scale = 1.0;
        let dz = 28.0;
        // 12 o'clock, 3 o'clock, 6 o'clock, 9 o'clock.
        assert_eq!(select_index(180.0, 60.0, size, scale, 4, dz), Some(0));
        assert_eq!(select_index(320.0, 180.0, size, scale, 4, dz), Some(1));
        assert_eq!(select_index(180.0, 320.0, size, scale, 4, dz), Some(2));
        assert_eq!(select_index(40.0, 180.0, size, scale, 4, dz), Some(3));
    }

    #[test]
    fn boundary_follows_clockwise_sector_centres() {
        // At 45 degrees the point belongs to the sector centred on 3 o'clock.
        let p = 180.0 + 100.0 * (std::f32::consts::FRAC_PI_4).sin();
        let q = 180.0 - 100.0 * (std::f32::consts::FRAC_PI_4).cos();
        assert_eq!(select_index(p, q, 360.0, 1.0, 4, 28.0), Some(1));
        // Just before 45 degrees belongs to the 12 o'clock sector.
        let p2 = 180.0 + 100.0 * (std::f32::consts::FRAC_PI_4 - 0.02).sin();
        let q2 = 180.0 - 100.0 * (std::f32::consts::FRAC_PI_4 - 0.02).cos();
        assert_eq!(select_index(p2, q2, 360.0, 1.0, 4, 28.0), Some(0));
    }

    #[test]
    fn dead_zone_and_single_item() {
        assert_eq!(select_index(185.0, 175.0, 360.0, 1.0, 8, 28.0), None);
        assert_eq!(select_index(180.0, 180.0, 360.0, 1.0, 1, 28.0), Some(0));
        assert_eq!(select_index(180.0, 180.0, 360.0, 1.0, 0, 28.0), None);
    }

    #[test]
    fn eight_items_cover_all_sectors() {
        let mut seen = std::collections::HashSet::new();
        for i in 0..8 {
            let angle = i as f32 * TAU / 8.0;
            let x = 180.0 + 100.0 * angle.sin();
            let y = 180.0 - 100.0 * angle.cos();
            seen.insert(select_index(x, y, 360.0, 1.0, 8, 28.0));
        }
        assert_eq!(seen.len(), 8);
    }

    #[test]
    fn dpi_scaling_matches_pointer_space() {
        // 200% DPI: 360 DIP wheel is 720 px, centre at 360 px.
        let size = 720.0;
        let scale = 2.0;
        assert_eq!(select_index(360.0, 120.0, size, scale, 4, 28.0), Some(0));
        assert_eq!(select_index(640.0, 360.0, size, scale, 4, 28.0), Some(1));
        // 40 px from centre is only 20 DIP: inside the dead zone.
        assert_eq!(select_index(400.0, 360.0, size, scale, 4, 28.0), None);
    }

    #[test]
    fn geometry_is_clamped_to_work_area() {
        let work = WorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let g = compute_geometry(10, 10, 360, 96, work);
        assert_eq!(g.size_px, 360);
        assert_eq!(g.top_left_x, 0);
        assert_eq!(g.top_left_y, 0);
        assert_eq!(g.center_x, 180);

        let g2 = compute_geometry(1910, 1030, 360, 96, work);
        assert_eq!(g2.top_left_x, 1920 - 360);
        assert_eq!(g2.top_left_y, 1040 - 360);

        let g3 = compute_geometry(960, 520, 360, 96, work);
        assert_eq!(g3.center_x, 960);
        assert_eq!(g3.center_y, 520);
    }
}
