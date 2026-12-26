use ratatui::style::Color;

fn luminance(colour: Color) -> f64 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |i: u8| STEPS[usize::from(i % 6)];
    let rgb = match colour {
        Color::Rgb(r, g, b) => [r, g, b],
        Color::Indexed(i @ 232..) => [8 + 10 * (i - 232); 3],
        Color::Indexed(i @ 16..) => [(i - 16) / 36, (i - 16) / 6, i - 16].map(step),
        other => panic!("{other:?} has no known red, green and blue"),
    };
    let [r, g, b] = rgb.map(|v| match f64::from(v) / 255.0 {
        v if v <= 0.04045 => v / 12.92,
        v => ((v + 0.055) / 1.055).powf(2.4),
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

pub fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}
