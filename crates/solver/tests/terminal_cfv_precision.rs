//! Regression tests for CPU terminal CFV precision.
use solver::{
    combo_to_string,
    evaluator::evaluate7,
    game::{fold_cfv, showdown_cfv, Dealt, HandInfo},
    Solver, Spot, SpotConfig, TreeConfig,
};

fn name(h: &HandInfo) -> String {
    combo_to_string(h.c1, h.c2)
}

// Direct, disjoint-pair enumeration. Never subtract blockers from a total.
fn terminals(
    s: &Spot,
    p: usize,
    i: usize,
    reach: &[f32],
    put: f64,
    payouts: [f32; 3],
) -> (f64, [f64; 2], [f32; 2]) {
    let (own, opp) = (&s.hands[p], &s.hands[1 - p]);
    let same = &s.same_combo[p];
    let [win, lose, tie] = payouts;
    let mut fold = vec![0.; own.len()];
    let mut show = vec![0.; own.len()];
    fold_cfv(own, opp, reach, same, -put as f32, &mut fold);
    showdown_cfv(
        s.river.get(&Dealt::default()),
        p,
        own,
        opp,
        reach,
        same,
        win,
        lose,
        tie,
        &mut show,
    );

    let rank = |h: &HandInfo| {
        let mut cards = s.board.clone();
        cards.extend([h.c1, h.c2]);
        evaluate7(&cards)
    };
    let hero = rank(&own[i]);
    let (mut mass, mut payoff) = (0., 0.);
    for (h, &w) in opp.iter().zip(reach) {
        if own[i].mask & h.mask == 0 {
            let other = rank(h);
            let value = if hero > other {
                win
            } else if hero < other {
                lose
            } else {
                tie
            };
            mass += w as f64;
            payoff += w as f64 * value as f64;
        }
    }
    (mass, [-put * mass, payoff], [fold[i], show[i]])
}

fn spot(board: &str, hero: &str, rival: &str, rake_pct: f64) -> Spot {
    Spot::new(SpotConfig {
        board: board.into(),
        range_oop: hero.into(),
        range_ip: rival.into(),
        tree: TreeConfig {
            starting_pot: 14.,
            rake_pct,
            ..Default::default()
        },
    })
    .unwrap()
}

#[test]
fn blockers_and_raked_tie() {
    // All compatible mass is tied. The identical combo blocks both cards.
    let tiny = 2f32.powi(-26);
    for rake in [0., 0.05] {
        let mut s = spot("2s3d5h8cTs", "AhKh", "AhKh,AsKs", rake);
        let w: Vec<_> = s.hands[1]
            .iter()
            .map(|h| if name(h) == "AhKh" { 1. } else { tiny })
            .collect();
        let tie = (-7. * rake) as f32;
        let (m, exact, raw) = terminals(&s, 0, 0, &w, 7., [(7. - 14. * rake) as f32, -7., tie]);
        assert_eq!(m, tiny as f64);
        assert_eq!(exact[1], tie as f64 * m);
        assert_eq!(raw, exact.map(|x| x as f32));
        let fold_ev = raw[0] as f64 / m + 7.;
        assert_eq!(fold_ev, 0.);
        s.weights[1] = w;
        let view = Solver::new(s.into()).node_view(&[]).unwrap();
        let h = &view.players[0].hands[0];
        assert_eq!(h.eq, Some(0.5));
        assert_eq!(h.ev, Some(7. + tie));
        println!("rake={rake} CFV={raw:?} fold={fold_ev} showdown={:?}", h.ev);
    }
}

#[test]
fn nearly_balanced_showdown() {
    // Even with no identical combo, f32 lower mass loses a small net win.
    let s = spot("2s3d5h8cTs", "AhKh", "QdJd,QhJh,ThTc", 0.);
    let tiny = 2f32.powi(-26);
    let w: Vec<_> = s.hands[1]
        .iter()
        .map(|h| if name(h) == "QhJh" { tiny } else { 0.5 })
        .collect();
    let (_, reference, raw) = terminals(&s, 0, 0, &w, 7., [7., -7., 0.]);
    assert_eq!(reference[1], 7. * tiny as f64);
    assert_eq!(raw[1], 7. * tiny);
}

#[test]
fn scales_and_collisions() {
    for same in ["", ",AhKh"] {
        let s = spot(
            "2s3d5h8cTs",
            "AhKh",
            &format!("AhQd,AdKh,AsKs,QdJd,ThTc,TsTc{same}"),
            0.,
        );
        assert_eq!(s.hands[1].len(), if same.is_empty() { 5 } else { 6 }); // Ts on board
        for scale in [0., 2f32.powi(-80), 2f32.powi(-28), 0.125, 1.] {
            for active in ["none", "AsKs", "QdJd", "ThTc", "all"] {
                let w: Vec<_> = s.hands[1]
                    .iter()
                    .enumerate()
                    .map(|(i, h)| {
                        if h.mask & s.hands[0][0].mask != 0 || name(h) == active || active == "all"
                        {
                            scale * (i + 1) as f32 / 8.
                        } else {
                            0.
                        }
                    })
                    .collect();
                for payouts in [[7., -7., 0.], [6., -7., -0.5]] {
                    let (m, exact, raw) = terminals(&s, 0, 0, &w, 7., payouts);
                    assert_eq!(raw, exact.map(|v| v as f32));
                    if m > 0. {
                        for (a, b) in raw.into_iter().zip(exact) {
                            assert!((a as f64 / m - b / m).abs() < 1e-6);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn showdown_cfv_reuses_thread_local_across_sizes_and_threads() {
    use rayon::prelude::*;

    // Exact dyadic weights keep both sorted prefix sweeps and direct disjoint
    // enumeration free of f64 rounding noise so outputs match bit-for-bit.
    let check_all = |s: &Spot, p: usize, payouts: [f32; 3]| {
        let (own, opp) = (&s.hands[p], &s.hands[1 - p]);
        let reach: Vec<f32> = (0..opp.len())
            .map(|j| (((j * 5 + 3) % 7) + 1) as f32 / 8.0)
            .collect();
        let [win, lose, tie] = payouts;
        let mut got = vec![0f32; own.len()];
        showdown_cfv(
            s.river.get(&Dealt::default()),
            p,
            own,
            opp,
            &reach,
            &s.same_combo[p],
            win,
            lose,
            tie,
            &mut got,
        );
        let rank = |h: &HandInfo| {
            let mut cards = s.board.clone();
            cards.extend([h.c1, h.c2]);
            evaluate7(&cards)
        };
        let opp_ranks: Vec<u32> = opp.iter().map(rank).collect();
        for (i, h) in own.iter().enumerate() {
            let hr = rank(h);
            let mut exact = 0f64;
            for ((oh, &or), &w) in opp.iter().zip(&opp_ranks).zip(&reach) {
                if h.mask & oh.mask == 0 {
                    let v = if hr > or {
                        win
                    } else if hr < or {
                        lose
                    } else {
                        tie
                    };
                    exact += w as f64 * v as f64;
                }
            }
            assert_eq!(got[i], exact as f32, "hand {i} payouts={payouts:?}");
        }
    };

    let wide = spot(
        "AsKdQcJh2s",
        "AA-88,AK-AT,KQ-KT,QJ-QT,JT,98s,87s",
        "AA-88,AK-AT,KQ-KT,QJ-QT,JT,98s,87s",
        0.0,
    );
    let tiny = spot("2s3d5h8cTs", "AhKh,AsKs", "AhKh,AsKs,QdJd", 0.0);
    assert!(wide.hands[0].len() > 100 && tiny.hands[0].len() == 2);

    // Same thread: large -> tiny -> large with both tie == 0 and tie != 0.
    for payouts in [[7., -7., 0.], [6.5, -7., -0.25]] {
        check_all(&wide, 0, payouts);
        check_all(&tiny, 0, payouts);
        check_all(&wide, 1, payouts);
        check_all(&tiny, 1, payouts);
    }

    // Parallel threads share no state through the thread-local scratch buffer.
    let jobs: Vec<(bool, usize, [f32; 3])> = (0..16)
        .map(|k| {
            let is_wide = k % 2 == 0;
            let p = (k / 2) % 2;
            let payouts = if k % 4 < 2 {
                [7., -7., 0.]
            } else {
                [6.5, -7., -0.25]
            };
            (is_wide, p, payouts)
        })
        .collect();
    jobs.into_par_iter().for_each(|(is_wide, p, payouts)| {
        check_all(if is_wide { &wide } else { &tiny }, p, payouts);
    });
}
