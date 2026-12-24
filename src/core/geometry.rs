//! Points and rectangles in pixels.

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn max_x(&self) -> f64 {
        self.x + self.w
    }

    pub fn max_y(&self) -> f64 {
        self.y + self.h
    }

    pub fn middle(&self) -> Point {
        Point::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.max_x() && p.y >= self.y && p.y < self.max_y()
    }

    /// All of the other one is in this one.
    pub fn holds(&self, o: &Rect) -> bool {
        o.x >= self.x && o.max_x() <= self.max_x() && o.y >= self.y && o.max_y() <= self.max_y()
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn intersection(&self, o: &Rect) -> Option<Rect> {
        let x1 = self.x.max(o.x);
        let y1 = self.y.max(o.y);
        let x2 = self.max_x().min(o.max_x());
        let y2 = self.max_y().min(o.max_y());
        (x2 > x1 && y2 > y1).then(|| Rect::new(x1, y1, x2 - x1, y2 - y1))
    }

    /// The smallest one that has both inside.
    pub fn union(self, o: Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(x, y, self.max_x().max(o.max_x()) - x, self.max_y().max(o.max_y()) - y)
    }

    pub fn inset(&self, d: f64) -> Rect {
        Rect::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
}

/// Where the image the model sees on the desktop is located: the captured monitor rectangle (in physical pixels of
/// the virtual desktop) and the size of the sent image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub display: Rect,
    pub width: u32,
    pub height: u32,
}

impl Geometry {
    pub fn scale_x(&self) -> f64 {
        self.display.w / self.width.max(1) as f64
    }

    pub fn scale_y(&self) -> f64 {
        self.display.h / self.height.max(1) as f64
    }

    /// A point in the image in desktop coordinates. None if it falls outside the image (like OVC: 1280 is already
    /// outside a 1280 image).
    pub fn point(&self, x: f64, y: f64) -> Option<Point> {
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x >= self.width as f64 || y >= self.height as f64 {
            return None;
        }
        Some(Point::new(self.display.x + x * self.scale_x(), self.display.y + y * self.scale_y()))
    }

    /// A point on the desktop in image pixels.
    pub fn to_image(self, p: Point) -> Point {
        Point::new((p.x - self.display.x) / self.scale_x(), (p.y - self.display.y) / self.scale_y())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_image_to_desktop() {
        let g = Geometry { display: Rect::new(1920.0, 0.0, 2560.0, 1440.0), width: 1280, height: 720 };
        assert_eq!(g.point(640.0, 360.0), Some(Point::new(1920.0 + 1280.0, 720.0)));
        assert_eq!(g.point(-1.0, 3.0), None);
        assert_eq!(g.point(1281.0, 3.0), None);
        assert_eq!(g.point(1280.0, 3.0), None);
        let p = g.point(1279.5, 719.5).unwrap();
        assert!(p.x < 1920.0 + 2560.0 && p.y < 1440.0);
        let back = g.to_image(Point::new(1920.0 + 1280.0, 720.0));
        assert_eq!(back, Point::new(640.0, 360.0));
    }
}
