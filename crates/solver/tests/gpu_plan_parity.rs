//! CPU checks of the HU upload plan. No CUDA or HIP driver is needed.
#![cfg(feature = "card")]

use solver::{
    clusters::Clusters,
    gpu::plan::{GpuPlan, HuLayout, LevelSpan, PlanOptions, RiverMode, SweepSpans},
    icm::postflop::PostflopIcm,
    parse_sizes,
    seven_deuce::SevenDeucePrize,
    Spot, SpotConfig, StreetSizing, TreeConfig,
};

// The reference is a3978fd60, including the order of tied showdowns, empty
// span starts, unused nodes, and the sign bit of zero. Mix logical words and
// lengths explicitly so this doesn't depend on padding or Vec capacities.
struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn word(&mut self, word: u64) {
        self.0 = (self.0 ^ word).wrapping_mul(0x100_0000_01b3);
    }

    fn list<T: Field>(&mut self, values: &[T]) {
        self.word(values.len() as u64);
        for value in values {
            value.record(self);
        }
    }
}

trait Field {
    fn record(&self, d: &mut Digest);
}

macro_rules! integer {
    ($($t:ty),*) => {$(
        impl Field for $t {
            fn record(&self, d: &mut Digest) {
                d.word(*self as u64);
            }
        }
    )*};
}
integer!(u8, u32, i32, u64, usize, bool);

impl Field for f32 {
    fn record(&self, d: &mut Digest) {
        d.word(self.to_bits() as u64);
    }
}

impl<T: Field> Field for Vec<T> {
    fn record(&self, d: &mut Digest) {
        d.list(self);
    }
}

impl<T: Field, const N: usize> Field for [T; N] {
    fn record(&self, d: &mut Digest) {
        d.list(self);
    }
}

impl Field for LevelSpan {
    fn record(&self, d: &mut Digest) {
        self.start.record(d);
        self.count.record(d);
    }
}

impl Field for SweepSpans {
    fn record(&self, d: &mut Digest) {
        self.entry.record(d);
        self.levels.len().record(d);
        for l in &self.levels {
            [l.action, l.edge, l.chance, l.fold, l.show].record(d);
        }
    }
}

fn plan_digest(p: &GpuPlan) -> u64 {
    let mut d = Digest::new();
    macro_rules! fields {
        ($($field:ident),+ $(,)?) => { $(p.$field.record(&mut d);)+ };
    }
    fields!(
        num_levels,
        nh,
        nh_max,
        num_nodes,
        iso_active,
        action_nodes,
        action_spans,
        chance_parents,
        chance_children,
        chance_cards,
        chance_spans,
        chance_nodes,
        chance_node_spans,
        fold_nodes,
        fold_spans,
        show_nodes,
        show_spans,
        cc_start,
        cc_count,
        cc_card,
        cc_child,
        cc_perm,
        hand_perm_flat,
        node_player,
        node_na,
        node_data_off,
        arena_elements,
        node_children_start,
        node_twin,
        node_tlose,
        node_ttie,
        payoff_stride,
        node_cdiv,
        node_river_slot,
        reach_src,
        reach_slot,
        reach_blocks,
        cfv_slot,
        cfv_blocks,
        terminal_scratch,
        children_len,
        sweeps,
        groups,
        hand_c1,
        hand_c2,
        hand_mask,
        same_combo,
        weights,
        num_slots,
        riv_off,
        riv_cnt,
        riv_sorted_idx,
        riv_sorted_str,
        riv_rank_bounds,
        riv_card_bounds,
        riv_card_off,
        riv_card_pos,
        riv_max_cnt,
    );
    p.small.is_some().record(&mut d);
    if let Some(small) = &p.small {
        small.river.kernel_code().record(&mut d);
        small.river_elements.record(&mut d);
        small.node_street.record(&mut d);
    }
    d.0
}

fn layout_digest(layout: &HuLayout) -> u64 {
    let mut d = Digest::new();
    layout.seg.record(&mut d);
    layout.level.record(&mut d);
    layout.cards.record(&mut d);
    layout.root_owners.record(&mut d);
    layout.root_width.record(&mut d);
    layout.card_owners.record(&mut d);
    layout.card_width.record(&mut d);
    layout.num_roots.record(&mut d);
    layout.nh.record(&mut d);
    layout.small.record(&mut d);
    d.0
}

const GROUPS: Clusters = Clusters {
    turns: 5,
    rivers: 4,
};

fn fixture(board: &str) -> Spot {
    let sizing = StreetSizing {
        bet: parse_sizes("50").unwrap(),
        raise: parse_sizes("a").unwrap(),
        donk: Vec::new(),
    };
    let mut config = SpotConfig {
        board: board.into(),
        range_oop: "AA,QQ,TT,AKs:0.75,JTs,87s,72o".into(),
        range_ip: "KK,TT,88,KQs,A5s,72s:0.25".into(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 16.0,
            oop: std::array::from_fn(|_| sizing.clone()),
            ip: std::array::from_fn(|_| sizing.clone()),
            ..Default::default()
        },
    };
    match board {
        "KsKd7h2c" => {
            config.tree.icm = Some(PostflopIcm {
                before_hand: None,
                payouts: vec![50., 30., 20.],
                behind: Some(vec![16., 30.]),
                others: vec![8., 25.],
                field_groups: vec![],
                bounties: None,
            });
        }
        "KsQs4d4c" => {
            config.range_oop.push_str(",AcJh:0.2,Ad9h:0.3");
            config.tree.seven_deuce = Some(SevenDeucePrize {
                gain: 9.0,
                pay: 1.5,
                suited: true,
            });
        }
        "Qs7h2d9s" => {
            // Only forced decisions followed by terminal group roots. A
            // river can remove all hands of one player from the sorted list.
            config.tree.oop = Default::default();
            config.tree.ip = Default::default();
            config.range_oop = "AsKs".into();
            config.range_ip = "AhKh".into();
        }
        "8s8h3d" => {
            config.tree.single_action_rows = Some(true);
            config.tree.rake_pct = 0.05;
            config.tree.rake_cap = 1.25;
        }
        _ => {}
    }
    Spot::new(config).unwrap()
}

fn check_plan(spot: &Spot, iso: bool, opts: PlanOptions, k: usize) -> [u64; 3] {
    let mut plan = GpuPlan::build_with(spot, iso, &opts);
    let layout = HuLayout::from_plan(spot, &plan);
    let resident = plan_digest(&plan);
    let shape = layout_digest(&layout);
    if !opts.terminal_scratch && opts.small.is_none() && opts.clusters.is_none() {
        assert_eq!(plan_digest(&GpuPlan::build(spot, iso)), resident);
    }
    assert_eq!(plan.num_nodes, spot.tree.nodes.len());
    assert_eq!(plan.payoff_stride != 0, spot.icm.is_some());
    assert_eq!(plan.reach_slot[0][0], 0);
    assert_eq!(plan.reach_slot[1][0], 0);
    assert_eq!(plan.cfv_slot[0], 0);
    for (i, &l) in layout.level.iter().enumerate() {
        assert_eq!(l == u32::MAX, plan.cfv_slot[i] == u32::MAX);
        if l == u32::MAX {
            assert_eq!(plan.node_river_slot[i], -1);
            assert_eq!([plan.reach_slot[0][i], plan.reach_slot[1][i]], [0; 2]);
        }
    }
    for p in 0..2 {
        let mut end = 0;
        for slot in 0..plan.num_slots {
            let offsets = &plan.riv_card_off[p][slot * 53..][..53];
            assert_eq!(plan.riv_off[p][slot], end);
            assert_eq!(offsets[0], 2 * end);
            end += plan.riv_cnt[p][slot];
            assert_eq!(offsets[52], 2 * end);
            assert!(offsets.windows(2).all(|pair| pair[0] <= pair[1]));
        }
        assert_eq!(plan.riv_card_pos[p].len(), 2 * end as usize);
    }
    let groups = if k == 0 {
        let (r, c) = layout.grouped_staging(&layout.chunks(4));
        layout.group_cards(r + c).unwrap()
    } else {
        layout.chunks(k)
    };
    plan.regroup(spot, &layout, &groups).unwrap();
    assert_eq!(
        layout.grouped_blocks(&groups),
        (plan.reach_blocks, plan.cfv_blocks)
    );
    let (r, c) = layout.grouped_staging(&groups);
    assert_eq!(r + c, plan.staging_bytes());
    let grouped = plan_digest(&plan);
    let rebuilt = GpuPlan::build_grouped(spot, iso, &opts, &groups).unwrap();
    assert_eq!(plan_digest(&rebuilt), grouped);
    [resident, shape, grouped]
}

// Each row checks resident, first-layer and grouped fields, first without
// suit isomorphism and then with it. Zero uses the greedy scratch budget.
#[test]
fn plans_match_a3978fd60() {
    use RiverMode::*;
    let cases = [
        (
            "AsKsQsJsTs",
            false,
            None,
            None,
            52,
            [
                [
                    0x70aa_3376_f0d9_4917,
                    0x0b22_e8dc_aee0_e44d,
                    0x6891_b496_ad19_e70f,
                ],
                [
                    0xec6a_4cb8_93e2_c234,
                    0x0b22_e8dc_aee0_e44d,
                    0xcc97_d3ce_0bbb_ea38,
                ],
            ],
        ),
        (
            "KsKd7h2c",
            false,
            None,
            None,
            3,
            [
                [
                    0x1bf1_ceee_e1d0_324c,
                    0xeed6_a406_a26c_b9f3,
                    0xe8ab_62f6_9f19_105c,
                ],
                [
                    0x1047_8510_f32c_951c,
                    0x45a2_95ab_7a35_4043,
                    0x8346_03db_e3b4_c9ea,
                ],
            ],
        ),
        (
            "KsQs4d4c",
            true,
            Some(I8RegretU16Strat),
            None,
            1,
            [
                [
                    0x38fb_147f_5ec6_6b05,
                    0x5a6b_8ee2_19f1_afae,
                    0x776a_4c09_db49_bb59,
                ],
                [
                    0x38fb_147f_5ec6_6b05,
                    0x5a6b_8ee2_19f1_afae,
                    0x776a_4c09_db49_bb59,
                ],
            ],
        ),
        (
            "Qs7h2d9s",
            false,
            Some(Exact16),
            None,
            52,
            [
                [
                    0xd2e9_d30d_c270_30f8,
                    0x2dcd_2f14_11d8_4279,
                    0xf513_d958_7ab0_efa8,
                ],
                [
                    0xd2e9_d30d_c270_30f8,
                    0x2dcd_2f14_11d8_4279,
                    0xf513_d958_7ab0_efa8,
                ],
            ],
        ),
        (
            "AsKsQs3s",
            false,
            Some(CompactU8Sqrt),
            Some(GROUPS),
            0,
            [
                [
                    0x4643_93ab_a730_b3a9,
                    0x9114_5173_3150_aa31,
                    0xdd1a_ed0a_b38e_6dbf,
                ],
                [
                    0x8fab_114c_b8c6_b705,
                    0xf548_5b40_d36a_9c34,
                    0x4f71_b5da_e027_ddab,
                ],
            ],
        ),
        (
            "Ks7h2d",
            false,
            None,
            None,
            52,
            [
                [
                    0xafac_96cc_3ef6_009e,
                    0xb978_f7e8_3d33_3888,
                    0xafdc_1978_2bc1_9d9a,
                ],
                [
                    0xafac_96cc_3ef6_009e,
                    0xb978_f7e8_3d33_3888,
                    0xafdc_1978_2bc1_9d9a,
                ],
            ],
        ),
        (
            "Js8s3s",
            true,
            Some(Exact16),
            None,
            1,
            [
                [
                    0xceee_71db_086f_8c06,
                    0xe9a1_694f_243d_c3f2,
                    0x0a13_965b_91bc_41a9,
                ],
                [
                    0x647e_9910_e1ca_5610,
                    0xafae_a8fd_0577_53b9,
                    0xbaa6_82ca_a366_13e5,
                ],
            ],
        ),
        (
            "8s8h3d",
            false,
            Some(I8RegretU16Strat),
            None,
            3,
            [
                [
                    0x1585_c5d7_d9aa_88d6,
                    0x76aa_acee_509b_1b8f,
                    0x7e7e_f427_a7e4_8448,
                ],
                [
                    0x782a_0f30_203d_bf13,
                    0xa967_0f5d_0011_3f01,
                    0x403c_0b94_81da_1ad1,
                ],
            ],
        ),
        (
            "Td9d6h",
            true,
            Some(CompactU8Sqrt),
            Some(GROUPS),
            0,
            [
                [
                    0xe923_8c08_3daf_40d2,
                    0x167e_b15f_3f44_1191,
                    0x23e2_554f_6d06_6535,
                ],
                [
                    0x2ef8_6e89_dd88_e527,
                    0xd4b2_640c_c81d_8f0b,
                    0x5afa_58cc_2936_6111,
                ],
            ],
        ),
    ];
    for (board, terminal_scratch, small, clusters, k, expected) in cases {
        let spot = fixture(board);
        let opts = PlanOptions {
            terminal_scratch,
            small,
            clusters,
        };
        let got = [false, true].map(|iso| check_plan(&spot, iso, opts, k));
        assert_eq!(got, expected, "{board}");
    }
}

#[test]
fn all_storage_modes_with_and_without_clusters() {
    let spot = fixture("Js8s3s2s");
    let mut d = Digest::new();
    for iso in [false, true] {
        for terminal_scratch in [false, true] {
            for small in std::iter::once(None).chain(RiverMode::ALL.map(Some)) {
                for clusters in [None, Some(GROUPS)] {
                    let opts = PlanOptions {
                        terminal_scratch,
                        small,
                        clusters,
                    };
                    check_plan(&spot, iso, opts, 3).record(&mut d);
                }
            }
        }
    }
    assert_eq!(d.0, 0x4685_281b_a59a_192b);
}

// A player can have exactly as many actions as a deal has card slots.
// The check and 51 distinct bets must all stay in the root segment.
#[test]
fn fifty_two_actions_are_not_a_deal() {
    let mut cfg = fixture("Qs7h2d9s").config;
    cfg.tree.add_allin = false;
    cfg.tree.oop[1].bet = (1..=51)
        .map(|p| solver::BetSize::PotPct(p as f64))
        .collect();
    let spot = Spot::new(cfg).unwrap();
    let plan = GpuPlan::build(&spot, false);
    assert_eq!((plan.node_na[0], plan.cc_count[0]), (52, 0));
    let layout = HuLayout::from_plan(&spot, &plan);
    assert_eq!(layout.cards.len(), 48);
    let first = plan.node_children_start[0] as usize;
    for &child in &spot.tree.children[first..][..52] {
        let n = child as usize;
        assert_eq!((layout.seg[n], layout.level[n]), (0, 1));
    }
    let got = check_plan(&spot, false, PlanOptions::default(), 3);
    assert_eq!(
        got,
        [
            0x3283_bc8e_77ce_1090,
            0xd7af_7133_1249_3a92,
            0xe47f_b405_7f0d_4c54
        ]
    );
}

// Reference greedy pass: retry the entire partition, including all earlier
// groups. Their even, odd and reach maxima need not come from the same group.
fn slow_groups(layout: &HuLayout, budget: u64) -> Option<Vec<Vec<u8>>> {
    let fits = |g: &[Vec<u8>]| {
        let (r, c) = layout.grouped_staging(g);
        r + c <= budget
    };
    let mut groups = vec![Vec::new()];
    for &c in &layout.cards {
        groups.last_mut().unwrap().push(c);
        if !fits(&groups) {
            groups.last_mut().unwrap().pop();
            groups.push(vec![c]);
            if !fits(&groups) {
                return None;
            }
        }
    }
    groups.retain(|g| !g.is_empty());
    Some(groups)
}

#[test]
fn greedy_budget_boundaries() {
    let mut layout = HuLayout {
        seg: vec![],
        level: vec![],
        cards: vec![0, 1, 4, 12, 51],
        root_owners: [2, 3],
        root_width: vec![1, 4, 2],
        card_owners: vec![[0; 2]; 52],
        card_width: vec![Vec::new(); 52],
        num_roots: 5,
        nh: [3, 7],
        small: false,
    };
    for (c, owners, widths) in [
        (0, [7, 1], vec![0, 2, 8]),
        (1, [1, 5], vec![0, 9, 1, 2]),
        (4, [2, 3], vec![0, 2, 3, 1, 6]),
        (12, [1, 1], vec![]),
        (51, [4, 4], vec![0, 5]),
    ] {
        layout.card_owners[c] = owners;
        layout.card_width[c] = widths;
    }
    assert_eq!(layout.grouped_blocks(&layout.chunks(1)), ([9, 8], 22));
    for small in [false, true] {
        layout.small = small;
        let (r, c) = layout.grouped_staging(&layout.chunks(52));
        for budget in 0..=r + c + 1 {
            assert_eq!(
                layout.group_cards(budget),
                slow_groups(&layout, budget),
                "small={small} budget={budget}"
            );
        }
    }
    // A greedy prefix can fail even though a fixed partition fits. Cards
    // 0 and 1 fit together, but their combined odd width leaves too little
    // room for card 4's even width. Keep the reference's None in this case.
    layout.card_width[4][4] = 14;
    for small in [false, true] {
        layout.small = small;
        let (r, c) = layout.grouped_staging(&layout.chunks(1));
        let (first_r, first_c) = layout.grouped_staging(&[vec![0, 1]]);
        assert!(first_r + first_c <= r + c);
        assert!(layout.group_cards(r + c).is_none());
    }
    layout.cards.clear();
    assert_eq!(layout.group_cards(0), Some(vec![]));
}

#[test]
fn partition_errors_and_reordered_groups() {
    let mut spot = fixture("Js8s3s2s");
    let mut plan = GpuPlan::build(&spot, true);
    let layout = HuLayout::from_plan(&spot, &plan);
    let before = plan_digest(&plan);
    let c = layout.cards[0];
    for bad in [
        vec![],
        vec![vec![]],
        vec![vec![c]],
        vec![vec![c], vec![c]],
        vec![vec![52]],
    ] {
        assert!(plan.regroup(&spot, &layout, &bad).is_err());
        assert_eq!(plan_digest(&plan), before);
    }
    assert_eq!(layout.chunks(0), layout.chunks(1));
    let mut groups = layout.chunks(3);
    let kind = spot.tree.nodes[0].kind;
    spot.tree.nodes[0].kind = u8::MAX;
    assert_eq!(
        plan.regroup(&spot, &layout, &groups).unwrap_err(),
        "unknown node kind"
    );
    assert_eq!(plan_digest(&plan), before);
    spot.tree.nodes[0].kind = kind;

    groups.reverse();
    for group in &mut groups {
        group.reverse();
    }
    let edges: Vec<_> = (0..plan.chance_parents.len())
        .map(|i| {
            (
                plan.chance_parents[i],
                plan.chance_children[i],
                plan.chance_cards[i],
            )
        })
        .collect();
    plan.regroup(&spot, &layout, &groups).unwrap();
    assert_eq!(plan.groups, groups);
    for (sweep, cards) in plan.sweeps[1..].iter().zip(&groups) {
        let sp = sweep.entry;
        let actual = (sp.start..sp.start + sp.count).map(|i| {
            let i = i as usize;
            (
                plan.chance_parents[i],
                plan.chance_children[i],
                plan.chance_cards[i],
            )
        });
        let expected = edges
            .iter()
            .copied()
            .filter(|&(_, _, card)| cards.contains(&(card as u8)));
        assert!(actual.eq(expected));
    }
    assert_eq!(
        plan.regroup(&spot, &layout, &groups).unwrap_err(),
        "regroup needs a resident plan"
    );
}
