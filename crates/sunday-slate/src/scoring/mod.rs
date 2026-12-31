pub mod service;

use crate::format::hundredths;

/// The score that wins a contest: the highest, and only when it beats zero.
/// A slate nobody has played yet scores every lineup at 0.0, and that has no
/// winner.
pub fn winning_score(points: impl IntoIterator<Item = f64>) -> Option<f64> {
    points.into_iter().reduce(f64::max).filter(|top| *top > 0.0)
}

/// Whether two scores count as the same score.
///
/// Rounds the way `format_points` does, so a co-winner is credited exactly
/// when the page shows equal figures. Exact `f64` equality would drop a
/// rightful co-winner whenever summation order left two identical stat lines
/// differing in the last bit.
pub fn ties(a: f64, b: f64) -> bool {
    hundredths(a) == hundredths(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::format_points;

    #[test]
    fn winning_score_is_the_maximum_above_zero() {
        assert_eq!(winning_score(vec![3.0, 17.5, 9.0]), Some(17.5));
        assert_eq!(winning_score(vec![4.25]), Some(4.25));
        assert_eq!(winning_score(Vec::<f64>::new()), None);
        assert_eq!(winning_score(vec![0.0, 0.0]), None);
        assert_eq!(winning_score(vec![-8.0, -2.0]), None);
    }

    #[test]
    fn two_scores_tie_exactly_when_they_display_the_same() {
        // The tie rule and the display rule are the same rounding, so a
        // co-winner is credited if and only if the page shows equal figures.
        for (a, b) in [(122.26, 122.26 + 1e-12), (9.999, 10.0), (0.0, -0.001)] {
            assert_eq!(ties(a, b), format_points(a) == format_points(b), "{a} {b}");
        }
    }

    #[test]
    fn ties_ignores_differences_below_display_precision() {
        // The same stat line summed in a different order can land a bit apart.
        assert!(ties(122.26, 122.26 + 1e-12));
        assert!(ties(0.0, 0.0));
        assert!(!ties(122.26, 122.27));
        assert!(!ties(10.0, 90.0));
    }
}
