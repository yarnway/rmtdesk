use egui::IconData;

/// Generates a crisp 64x64 RGBA application icon (modern obsidian rounded badge with dual-screen emerald emblem).
pub fn build_app_icon() -> IconData {
    const SIZE: usize = 64;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    let set_px = |buf: &mut [u8], x: usize, y: usize, c: [u8; 4]| {
        if x < SIZE && y < SIZE {
            let i = (y * SIZE + x) * 4;
            buf[i..i + 4].copy_from_slice(&c);
        }
    };

    let fill_rect = |buf: &mut [u8], x0: usize, y0: usize, x1: usize, y1: usize, c: [u8; 4]| {
        for y in y0..y1.min(SIZE) {
            for x in x0..x1.min(SIZE) {
                set_px(buf, x, y, c);
            }
        }
    };

    // 1. Rounded deep obsidian-teal gradient background (radius 14px)
    let r = 14.0f32;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let dx = (r - fx).max(0.0).max(fx - (SIZE as f32 - r));
            let dy = (r - fy).max(0.0).max(fy - (SIZE as f32 - r));
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= r {
                let t = (x + y) as f32 / (2.0 * SIZE as f32);
                let bg = [
                    (11.0 + 9.0 * t) as u8,
                    (20.0 + 28.0 * t) as u8,
                    (32.0 + 26.0 * t) as u8,
                    255,
                ];
                let border = if dist >= r - 2.0 {
                    [16, 185, 129, 255]
                } else {
                    bg
                };
                set_px(&mut rgba, x, y, border);
            }
        }
    }

    // 2. Secondary back monitor silhouette (top-right, sky accent)
    fill_rect(&mut rgba, 24, 13, 52, 34, [56, 189, 248, 255]);
    fill_rect(&mut rgba, 27, 16, 49, 31, [15, 29, 44, 255]);

    // 3. Primary front monitor frame (bottom-left, emerald accent)
    fill_rect(&mut rgba, 11, 21, 44, 44, [16, 185, 129, 255]);
    fill_rect(&mut rgba, 14, 24, 41, 41, [11, 22, 34, 255]);

    // 4. Inner bright screen bars (suggesting fast live desktop stream)
    fill_rect(&mut rgba, 17, 27, 38, 30, [52, 211, 153, 255]);
    fill_rect(&mut rgba, 17, 33, 29, 38, [56, 189, 248, 220]);
    fill_rect(&mut rgba, 31, 33, 38, 38, [167, 243, 208, 200]);

    // 5. Monitor stand & base
    fill_rect(&mut rgba, 25, 44, 30, 49, [16, 185, 129, 255]);
    fill_rect(&mut rgba, 19, 49, 36, 52, [52, 211, 153, 255]);

    IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}
