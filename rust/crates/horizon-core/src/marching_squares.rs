use glam::Vec2;

/// Which side of a square the contour can cross.
const TOP: i32 = 0;
const RIGHT: i32 = 1;
const BOTTOM: i32 = 2;
const LEFT: i32 = 3;
const NONE: i32 = -1;

/// Which sides the contour joins for each of the sixteen ways four cells can be solid, two lines at most.
/// The cells count 8 (top-left), 4 (top-right), 2 (bottom-right), and 1 (bottom-left).
/// Where only two opposite ones are solid they are taken to be apart, which keeps two things that only
/// touch at a corner as two things.
const SIDES: [i32; 64] = [
    NONE, NONE, NONE, NONE, // 0
    LEFT, BOTTOM, NONE, NONE, // 1
    BOTTOM, RIGHT, NONE, NONE, // 2
    LEFT, RIGHT, NONE, NONE, // 3
    TOP, RIGHT, NONE, NONE, // 4
    TOP, RIGHT, LEFT, BOTTOM, // 5 (ambiguous: separated)
    TOP, BOTTOM, NONE, NONE, // 6
    LEFT, TOP, NONE, NONE, // 7
    LEFT, TOP, NONE, NONE, // 8
    TOP, BOTTOM, NONE, NONE, // 9
    LEFT, TOP, BOTTOM, RIGHT, // 10 (ambiguous: separated)
    TOP, RIGHT, NONE, NONE, // 11
    LEFT, RIGHT, NONE, NONE, // 12
    BOTTOM, RIGHT, NONE, NONE, // 13
    LEFT, BOTTOM, NONE, NONE, // 14
    NONE, NONE, NONE, NONE, // 15
];

/// Traces the outlines of everything solid in a grid using marching squares.
///
/// `solid` is the grid row by row, the first row being the top one. `width` and `height` describe the grid.
/// `tolerance` is how far (in cells) an outline may stray from the grid outline before a point is kept;
/// `0.0` keeps every point.
///
/// Returns every outline as the points it goes through, the last joining up with the first. Coordinates are
/// in cells from the top-left corner of the grid, x to the right and y downwards, so the middle of the
/// first cell is `(0.5, 0.5)`.
pub fn trace(solid: &[bool], width: usize, height: usize, tolerance: f32) -> Vec<Vec<Vec2>> {
    let mut outlines = Vec::new();
    if width < 1 || height < 1 || solid.len() < width * height {
        return outlines;
    }

    // Every piece of outline as the two endpoints it joins. A point is where the outline crosses from one
    // cell to the next, halfway between them. Kept in halves of a cell so they are whole numbers.
    let mut ends: Vec<(i32, i32)> = Vec::new();
    let mut at: std::collections::HashMap<(i32, i32), (i32, i32)> =
        std::collections::HashMap::new();

    // The squares reach one past the grid all round so solid cells at the edge get an outline too.
    let w = width as i32;
    let h = height as i32;
    for y in -1..h {
        for x in -1..w {
            let kind = (if is_solid(solid, width, height, x, y) {
                8
            } else {
                0
            }) | (if is_solid(solid, width, height, x + 1, y) {
                4
            } else {
                0
            }) | (if is_solid(solid, width, height, x + 1, y + 1) {
                2
            } else {
                0
            }) | (if is_solid(solid, width, height, x, y + 1) {
                1
            } else {
                0
            });

            for line in 0..2 {
                let base = kind * 4 + line * 2;
                let from = SIDES[base as usize];
                let to = SIDES[base as usize + 1];
                if from == NONE {
                    break;
                }

                let piece = (ends.len() / 2) as i32;
                let a = point_on(from, x, y);
                let b = point_on(to, x, y);
                ends.push(a);
                ends.push(b);
                note(&mut at, a, piece);
                note(&mut at, b, piece);
            }
        }
    }

    // String pieces together into closed lines, following from a piece to the one sharing its far end.
    let mut used = vec![false; ends.len() / 2];
    let mut points: Vec<Vec2> = Vec::new();

    for start in 0..used.len() {
        if used[start] {
            continue;
        }

        points.clear();
        let mut piece = start as i32;
        let mut point = ends[start * 2];

        while piece >= 0 && !(used[piece as usize]) {
            used[piece as usize] = true;

            // In at one end and out at the other.
            let first = ends[piece as usize * 2];
            let second = ends[piece as usize * 2 + 1];
            point = if first == point { second } else { first };

            // In cells again, from the corner of the grid rather than the middle of its first cell.
            points.push(Vec2::new(
                point.0 as f32 * 0.5 + 0.5,
                point.1 as f32 * 0.5 + 0.5,
            ));

            let Some(&(one, other)) = at.get(&point) else {
                break;
            };
            piece = if one == piece { other } else { one };
        }

        if points.len() >= 3 {
            outlines.push(simplify(&points, tolerance));
        }
    }

    outlines
}

fn is_solid(solid: &[bool], width: usize, height: usize, x: i32, y: i32) -> bool {
    if x < 0 || y < 0 {
        return false;
    }
    let (x, y) = (x as usize, y as usize);
    x < width && y < height && solid[y * width + x]
}

/// Where the contour crosses a side of the square whose top-left cell is `(x, y)`, in halves of a cell
/// from the middle of the first one.
fn point_on(side: i32, x: i32, y: i32) -> (i32, i32) {
    match side {
        TOP => (x * 2 + 1, y * 2),
        RIGHT => (x * 2 + 2, y * 2 + 1),
        BOTTOM => (x * 2 + 1, y * 2 + 2),
        _ => (x * 2, y * 2 + 1), // LEFT
    }
}

fn note(at: &mut std::collections::HashMap<(i32, i32), (i32, i32)>, point: (i32, i32), piece: i32) {
    match at.get(&point).copied() {
        Some(known) => {
            at.insert(point, (known.0, piece));
        }
        None => {
            at.insert(point, (piece, -1));
        }
    }
}

/// Thins a closed line out (Ramer-Douglas-Peucker). Between two kept points, the one furthest from the
/// straight line between them is kept as well if it is further than `tolerance`, and so on.
fn simplify(points: &[Vec2], tolerance: f32) -> Vec<Vec2> {
    if tolerance <= 0.0 || points.len() < 4 {
        return points.to_vec();
    }

    // A closed line has no ends to start from; the first point and the one furthest from it will do.
    let mut far = 0usize;
    let mut furthest = 0.0f32;
    for (i, p) in points.iter().enumerate().skip(1) {
        let distance = points[0].distance_squared(*p);
        if distance > furthest {
            furthest = distance;
            far = i;
        }
    }

    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[far] = true;

    keep_range(points, &mut keep, 0, far, tolerance);
    keep_range(points, &mut keep, far, points.len(), tolerance);

    let mut kept = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        if keep[i] {
            kept.push(*p);
        }
    }
    kept
}

/// From one kept point to the next. `to` may be `points.len()`, meaning the first point come round again.
fn keep_range(points: &[Vec2], keep: &mut [bool], from: usize, to: usize, tolerance: f32) {
    if to <= from + 1 {
        return;
    }

    let start = points[from];
    let end = points[to % points.len()];
    let along = end - start;
    let length = along.length();

    let mut far: Option<usize> = None;
    let mut furthest = tolerance;
    for (i, p) in points.iter().enumerate().take(to).skip(from + 1) {
        let away = *p - start;
        let distance = if length > 0.0001 {
            (away.x * along.y - away.y * along.x).abs() / length
        } else {
            away.length()
        };
        if distance > furthest {
            furthest = distance;
            far = Some(i);
        }
    }

    let Some(far) = far else {
        return;
    };

    keep[far] = true;
    keep_range(points, keep, from, far, tolerance);
    keep_range(points, keep, far, to, tolerance);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: Vec2, b: Vec2) -> bool {
        a.distance(b) < 0.001
    }

    fn has_point(points: &[Vec2], target: Vec2) -> bool {
        points.iter().any(|p| approx_eq(*p, target))
    }

    fn signed_area(points: &[Vec2]) -> f32 {
        let mut area = 0.0;
        for i in 0..points.len() {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            area += a.x * b.y - b.x * a.y;
        }
        area * 0.5
    }

    #[test]
    fn empty_or_invalid_returns_no_outlines() {
        assert!(trace(&[], 0, 0, 0.75).is_empty());
        assert!(trace(&[true], 0, 1, 0.75).is_empty());
        assert!(trace(&[true], 1, 0, 0.75).is_empty());
        // Too-short buffer is treated as invalid.
        assert!(trace(&[true], 2, 2, 0.75).is_empty());
    }

    #[test]
    fn fully_empty_grid_has_no_contours() {
        let solid = vec![false; 4 * 3];
        assert!(trace(&solid, 4, 3, 0.75).is_empty());
    }

    #[test]
    fn single_cell_produces_diamond_contour() {
        let outlines = trace(&[true], 1, 1, 0.0);
        assert_eq!(outlines.len(), 1);
        let c = &outlines[0];
        assert_eq!(c.len(), 4);
        // The contour crosses the four sides around the single cell.
        assert!(has_point(c, Vec2::new(0.5, 0.0))); // top
        assert!(has_point(c, Vec2::new(1.0, 0.5))); // right
        assert!(has_point(c, Vec2::new(0.5, 1.0))); // bottom
        assert!(has_point(c, Vec2::new(0.0, 0.5))); // left
        // Marching-squares cuts corners, so a 1-cell outline is a diamond of area 0.5.
        assert!((signed_area(c).abs() - 0.5).abs() < 0.01);
    }

    #[test]
    fn solid_block_produces_one_outer_contour() {
        // 2x2 solid block in a 3x3 grid.
        #[rustfmt::skip]
        let solid = vec![
            true, true, false,
            true, true, false,
            false, false, false,
        ];
        let outlines = trace(&solid, 3, 3, 0.0);
        assert_eq!(outlines.len(), 1);
        let c = &outlines[0];
        // With tolerance 0 we keep every grid crossing; the outer boundary of a 2x2 block has 8 points.
        assert_eq!(c.len(), 8);
        assert!(has_point(c, Vec2::new(0.5, 0.0)));
        assert!(has_point(c, Vec2::new(2.0, 0.5)));
        assert!(has_point(c, Vec2::new(2.0, 1.5)));
        assert!(has_point(c, Vec2::new(1.5, 2.0)));
        assert!(has_point(c, Vec2::new(0.5, 2.0)));
        assert!(has_point(c, Vec2::new(0.0, 1.5)));
        // Chamfered 2x2 block: area 4.0 minus four 0.125 corner cuts = 3.5.
        assert!((signed_area(c).abs() - 3.5).abs() < 0.01);
    }

    #[test]
    fn hole_produces_outer_and_inner_contours() {
        // Donut: solid border, empty center.
        #[rustfmt::skip]
        let solid = vec![
            true, true, true,
            true, false, true,
            true, true, true,
        ];
        let outlines = trace(&solid, 3, 3, 0.0);
        assert_eq!(outlines.len(), 2, "expected outer and inner contours");

        let mut areas: Vec<f32> = outlines.iter().map(|c| signed_area(c).abs()).collect();
        areas.sort_by(|a, b| a.partial_cmp(b).unwrap());
        // Outer chamfered 3x3 boundary = 8.5; inner hole contour = 0.5.
        assert!((areas[0] - 0.5).abs() < 0.05, "inner area: {}", areas[0]);
        assert!((areas[1] - 8.5).abs() < 0.05, "outer area: {}", areas[1]);
    }

    #[test]
    fn ambiguous_diagonal_is_separated() {
        // Case 5 / 10: two solids touching only at a corner must produce two separate contours.
        // Layout:
        // # .
        // . #
        #[rustfmt::skip]
        let solid = vec![
            true, false,
            false, true,
        ];
        let outlines = trace(&solid, 2, 2, 0.0);
        assert_eq!(
            outlines.len(),
            2,
            "diagonal-touching cells must not merge into one contour"
        );
        for c in &outlines {
            assert!(c.len() >= 3);
            // Each is a single-cell diamond of area 0.5.
            assert!((signed_area(c).abs() - 0.5).abs() < 0.05);
        }
    }

    #[test]
    fn ambiguous_diagonal_other_orientation_is_separated() {
        // The opposite ambiguous orientation:
        // . #
        // # .
        #[rustfmt::skip]
        let solid = vec![
            false, true,
            true, false,
        ];
        let outlines = trace(&solid, 2, 2, 0.0);
        assert_eq!(outlines.len(), 2);
        for c in &outlines {
            assert!((signed_area(c).abs() - 0.5).abs() < 0.05);
        }
    }

    #[test]
    fn simplification_reduces_collinear_points() {
        // A long horizontal solid bar produces many collinear points at tolerance 0.
        // A small tolerance removes collinear points but keeps the chamfered ends.
        let width = 8;
        let height = 1;
        let solid = vec![true; width * height];
        let full = trace(&solid, width, height, 0.0);
        let simplified = trace(&solid, width, height, 0.4);

        assert_eq!(full.len(), 1);
        assert_eq!(simplified.len(), 1);
        assert_eq!(full[0].len(), 18);
        assert!(
            simplified[0].len() < full[0].len(),
            "simplified {} should have fewer points than full {}",
            simplified[0].len(),
            full[0].len()
        );
        // Chamfered 8x1 bar: area 8.0 - 0.5 = 7.5.
        assert!((signed_area(&full[0]).abs() - 7.5).abs() < 0.05);
        assert!((signed_area(&simplified[0]).abs() - 7.5).abs() < 0.05);
        // The 6-point chamfered rectangle (4 edge endpoints + 2 end midpoints).
        assert_eq!(simplified[0].len(), 6);
    }

    #[test]
    fn concave_shape_preserves_notch() {
        // U shape: the top-middle empty cell creates a concave notch that must remain.
        // # . #
        // # . #
        // # # #
        #[rustfmt::skip]
        let solid = vec![
            true, false, true,
            true, false, true,
            true, true,  true,
        ];
        let outlines = trace(&solid, 3, 3, 0.0);
        assert_eq!(outlines.len(), 1);
        let c = &outlines[0];
        // 7 solid cells, chamfered outer corners and inner notch => area 6.5.
        assert!((signed_area(c).abs() - 6.5).abs() < 0.1);
        // Notch points (the contour dips down into the gap at column 1).
        assert!(has_point(c, Vec2::new(1.0, 0.5)));
        assert!(has_point(c, Vec2::new(1.0, 1.5)));
        assert!(has_point(c, Vec2::new(1.5, 2.0)));
        assert!(has_point(c, Vec2::new(2.0, 1.5)));
        assert!(has_point(c, Vec2::new(2.0, 0.5)));
        // Concave shape must not collapse to a simple box.
        assert!(c.len() > 4);
    }
}
