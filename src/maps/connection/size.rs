//! The size a hole has to be, when where it leads settles it.

use super::super::command::Tx;
use super::super::error::Result;
use super::super::naming::bookmark::is_wormhole_class;
use super::WormholeSize;
use crate::util::security::ccp_round_security;

/// One end of a hole, as far as its size can be read off it.
struct End {
    solar_system_id: i64,
    class: Option<i32>,
    security: f64,
}

/// Nothing bigger than a frigate reaches a C13 and nothing bigger than a battlecruiser
/// reaches a C1, so one such end is enough, which is all an unmapped hole has. Thera to
/// highsec and Turnur to wormhole space take both ends. The pilot's own pick and the
/// signature's type come first; this is for the hole that said neither.
/// Mirrors `heuristicSize` in the frontend, which does the same before the server answers.
fn size_from_ends(ends: &[End]) -> Option<WormholeSize> {
    const TURNUR: i64 = 30002086;
    const THERA_CLASS: i32 = 12;
    const HIGHSEC_CLASS: i32 = 7;

    if ends.iter().any(|e| e.class == Some(13)) {
        return Some(WormholeSize::Small);
    }
    if ends.iter().any(|e| e.class == Some(1)) {
        return Some(WormholeSize::Medium);
    }
    let [a, b] = ends else {
        return None;
    };
    let highsec = |e: &End| e.class == Some(HIGHSEC_CLASS) || ccp_round_security(e.security) >= 0.5;
    let thera = |e: &End| e.class == Some(THERA_CLASS);
    let turnur = |e: &End| e.solar_system_id == TURNUR;
    let wormhole = |e: &End| is_wormhole_class(e.class);
    let either =
        |x: &dyn Fn(&End) -> bool, y: &dyn Fn(&End) -> bool| (x(a) && y(b)) || (x(b) && y(a));
    (either(&thera, &highsec) || either(&turnur, &wormhole)).then_some(WormholeSize::Medium)
}

/// The size of a hole between these systems: both ends, or the one that is known.
pub(in crate::maps) async fn size_between(
    tx: &mut Tx<'_>,
    solar_system_ids: &[i64],
) -> Result<Option<WormholeSize>> {
    let rows = sqlx::query!(
        "select id, wormhole_class_id, security_status from solar_systems where id = any($1)",
        solar_system_ids,
    )
    .fetch_all(&mut **tx)
    .await?;
    let ends: Vec<End> = rows
        .into_iter()
        .map(|r| End {
            solar_system_id: r.id,
            class: r.wormhole_class_id,
            security: r.security_status,
        })
        .collect();
    Ok(size_from_ends(&ends))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(solar_system_id: i64, class: Option<i32>, security: f64) -> End {
        End {
            solar_system_id,
            class,
            security,
        }
    }

    #[test]
    fn thera_to_highsec_and_turnur_to_wormhole_space_are_medium() {
        let thera = || end(31000005, Some(12), -0.99);
        let turnur = || end(30002086, Some(8), 0.4);
        let highsec = || end(30000142, Some(7), 0.95);
        let lowsec = || end(30002087, Some(8), 0.3);
        let c5 = || end(31002000, Some(5), -1.0);

        let between = |a: End, b: End| size_from_ends(&[a, b]);
        assert_eq!(between(thera(), highsec()), Some(WormholeSize::Medium));
        assert_eq!(between(highsec(), thera()), Some(WormholeSize::Medium));
        assert_eq!(between(thera(), lowsec()), None);
        assert_eq!(between(turnur(), c5()), Some(WormholeSize::Medium));
        assert_eq!(between(turnur(), lowsec()), None);
        assert_eq!(between(c5(), highsec()), None);
    }

    #[test]
    fn one_known_end_is_enough_for_a_c1_or_a_c13() {
        let c1 = end(31000001, Some(1), -1.0);
        let c13 = end(31000006, Some(13), -1.0);
        let thera = end(31000005, Some(12), -0.99);

        assert_eq!(size_from_ends(&[c1]), Some(WormholeSize::Medium));
        assert_eq!(size_from_ends(&[c13]), Some(WormholeSize::Small));
        assert_eq!(size_from_ends(&[thera]), None);
        assert_eq!(size_from_ends(&[]), None);
    }
}
