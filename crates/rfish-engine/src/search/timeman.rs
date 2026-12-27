//! The time manager: how long one move gets.
//!
//! Two numbers come out of it. The *optimum* is the point past which a new iteration
//! should not be STARTED — stopping between iterations is free, because the last completed
//! one already has a best move. The *maximum* is the point past which the search stops
//! wherever it is, and losing on time is worse than any move it could still find.
//!
//! The manager outlives one move. `available_nodes` is a whole-game budget under
//! `nodestime`, and `original_time_adjust` is fixed on the first move of the game and
//! reused, so both live here and are cleared by [`TimeManagement::clear`] on `ucinewgame`
//! rather than being recomputed per `go`.
//!
//! Golden: `Stockfish/src/timeman.cpp`.

use std::time::Instant;

use crate::board::types::{Color, GamePly};
use crate::state::{Budget, Elapsed, Limits, SearchOptions, TimeBudget};

/// The clock model for one game.
#[derive(Clone, Copy, Debug)]
pub struct TimeManagement {
    start: Instant,
    optimum: i64,
    maximum: i64,
    use_nodes_time: bool,
    /// Nodes left in the game under `nodestime`; negative means "not yet initialised".
    available_nodes: i64,
    /// The `movestogo` the PREVIOUS move was given, so a cycle boundary can be recognised.
    ///
    /// A control that names its remaining moves counts DOWN, so the count going back up is
    /// the only signal that a new cycle's time has been added to the clock.
    previous_moves_to_go: i32,
    /// What one cycle of a cyclic control is worth in nodes, under `nodestime`.
    ///
    /// Derived once, from the first move's clock WITHOUT its increment, because that first
    /// clock already includes one.
    cyclic_budget: i64,
    /// The first move's time-left factor, held for the rest of the game; negative means
    /// "not yet computed".
    original_time_adjust: f64,
}

impl Default for TimeManagement {
    fn default() -> TimeManagement {
        TimeManagement {
            start: Instant::now(),
            optimum: TimeManagement::NO_BOUND,
            maximum: TimeManagement::NO_BOUND,
            use_nodes_time: false,
            available_nodes: -1,
            previous_moves_to_go: 0,
            cyclic_budget: 0,
            original_time_adjust: -1.0,
        }
    }
}

impl TimeManagement {
    /// What a move with no clock of its own is held to.
    ///
    /// Not zero, and not "unset". [`TimeManagement::budget`] hands both bounds to the
    /// workers unconditionally — `uses_time_management` is true whenever EITHER side has a
    /// clock — so every path out of [`TimeManagement::init`] has to leave a number the
    /// readers can act on, and zero is the number that means "stop on the first check".
    ///
    /// Half of `i64::MAX`, as upstream's `NoBound` is, so that a reader adding to it cannot
    /// overflow.
    const NO_BOUND: i64 = i64::MAX / 2;

    /// Forget the whole-game state. Called on `ucinewgame`.
    pub fn clear(&mut self) {
        self.available_nodes = -1;
        self.previous_moves_to_go = 0;
        self.original_time_adjust = -1.0;
    }

    /// Spend `nodes` of the game-long node budget.
    pub fn advance_nodes_time(&mut self, nodes: i64) {
        debug_assert!(self.use_nodes_time);
        self.available_nodes = (self.available_nodes - nodes).max(0);
    }

    /// The budget the workers enforce.
    #[must_use]
    pub fn budget(&self) -> TimeBudget {
        let (optimum, maximum) = (Elapsed::new(self.optimum), Elapsed::new(self.maximum));
        // The one place the flag becomes the bounds' container. Everything downstream reads
        // the pair through the arm, so a bound cannot be had without its unit.
        let budget = if self.use_nodes_time {
            Budget::Nodes { optimum, maximum }
        } else {
            Budget::Wall { optimum, maximum }
        };
        TimeBudget::new(self.start, budget)
    }

    /// True when the clock is being counted in nodes rather than milliseconds.
    #[must_use]
    pub fn uses_nodes_time(&self) -> bool {
        self.use_nodes_time
    }

    /// Work out the bounds for the current move.
    ///
    /// `limits` is taken by `&mut` because nodes-as-time REWRITES it: the clock, the
    /// increment, the overhead and `movetime` are all converted into node counts, and
    /// everything downstream then compares node counts against node counts. That conversion
    /// is upstream's, and doing it anywhere else would leave two units in play at once.
    pub fn init(&mut self, limits: &mut Limits, us: Color, ply: GamePly, opts: &SearchOptions) {
        let npmsec = opts.nodestime as i64;

        // With no clock there is nothing to divide up. `start` and `use_nodes_time` still
        // have to be right: `movetime` and the node limit are measured against them.
        self.start = limits.start.unwrap_or_else(Instant::now);
        self.use_nodes_time = npmsec != 0;

        // `movetime` joins the clock, the increment and the overhead in the budget's unit.
        // ABOVE the no-clock return, because `go movetime N` needs no clock at all: the path
        // that skips the rest of this function is the one where `movetime` is the only bound
        // there is.
        //
        // Saturating, and it cannot saturate on anything the shell accepts: the parse clamps
        // to `Limits::MAX_CLOCK_MS` and `nodestime`'s own maximum is four digits, so the
        // product stays well inside the `i64` that `check_time` casts it back to. Nothing in
        // the TYPE says so -- `Limits` is public and an embedder writes it directly -- and a
        // `u64` that wrapped here would cast to a NEGATIVE bound, which stops the search on
        // its first clock check.
        if self.use_nodes_time {
            limits.move_time = limits.move_time.map(|mt| mt.saturating_mul(opts.nodestime));
        }

        let side = us.index();
        // ZERO is the only clock that skips the rest, exactly as upstream's
        // `if (limits.time[us] == 0) return;`. A NEGATIVE clock never arrives from UCI --
        // `parse_limits` reads it as one millisecond, as upstream's does -- but this function
        // still budgets from one rather than treating it as "no clock", which took the
        // unmanaged path and searched on: `go wtime -100 btime 100` once went a full ply
        // deeper here than upstream, every time.
        //
        // The value is signed on the way in for the same reason: `TimePoint` is `int64`.
        let Some(mut time) = limits.time[side].map(|t| t as i64).filter(|&t| t != 0) else {
            // WRITTEN, not left. This path is reached with a clock for the OTHER side --
            // `go depth 3 btime 1000` while White is to move -- and `uses_time_management`
            // is true for it, so the workers read both bounds on every clock check. A bound
            // left unwritten holds the previous move's budget, or the default, and any value
            // below the elapsed count stops the search on its first check.
            self.optimum = TimeManagement::NO_BOUND;
            self.maximum = TimeManagement::NO_BOUND;
            return;
        };

        let mut move_overhead = opts.move_overhead as i64;
        let mut inc = limits.inc[side] as i64;
        // Read before the `nodestime` conversion below, which needs it to tell a new cycle
        // from a countdown within one.
        let movestogo = limits.moves_to_go.unwrap_or(0) as i32;

        // WARNING: to avoid losing on time, the `nodestime` value must be well BELOW the
        // engine's real speed. It is a budget the search is held to, not a measurement.
        if self.use_nodes_time {
            if self.available_nodes < 0 {
                // Once, at the start of the game. The first clock a cyclic control gives
                // already includes one increment, so a cycle is worth the clock WITHOUT it.
                self.available_nodes = npmsec.saturating_mul(time);
                self.cyclic_budget = npmsec.saturating_mul(time.saturating_sub(inc));
            } else if movestogo > 0
                && movestogo > self.previous_moves_to_go
                && self.cyclic_budget > 0
            {
                // A `movestogo` that went UP is a new cycle: the GUI has added its time to
                // the real clock, and nothing else would have told the node budget. Without
                // this the budget is the FIRST cycle's, spread over the whole game.
                self.available_nodes = self.available_nodes.saturating_add(self.cyclic_budget);
            }
            self.previous_moves_to_go = movestogo;

            time = self.available_nodes;
            inc = inc.saturating_mul(npmsec);
            move_overhead = move_overhead.saturating_mul(npmsec);
            limits.time[side] = Some(time as u64);
            limits.inc[side] = inc as u64;
            limits.npmsec = npmsec;
        }

        // Every constant below is calibrated against milliseconds, so scale back into them
        // before comparing and scale the result out again.
        let scale_factor = if self.use_nodes_time { npmsec } else { 1 };
        // FLOORED at one, and that floor is the whole of upstream 6e4c77f5. Under
        // `nodestime` the clock IS the node budget, so an `available_nodes` below `npmsec`
        // divides to zero — and zero reaches `log10` in the sudden-death arm below, where it
        // is negative infinity. It carries through `opt_constant` into an `opt_scale` of
        // negative infinity, and `original_time_adjust` is NEGATIVE on a short clock, so the
        // product is POSITIVE infinity. Upstream's C++ is undefined at the cast that
        // follows; Rust's saturates, so this port budgeted `i64::MAX` nodes for one move
        // rather than misbehaving — a different wrong answer to the same defect.
        let scaled_time = (time / scale_factor).max(1);

        let mut mtg = if movestogo != 0 { movestogo.min(50) } else { 50 };

        // Under a second, taper the horizon: planning fifty more moves out of 800 ms
        // allocates a budget too small to complete even one iteration.
        //
        // Only where the horizon is this engine's own guess, though. A cyclic control names
        // its remaining moves, so keep the count it gave rather than tapering to a horizon
        // shorter than the moves that must actually be played out of this clock -- tapering
        // there is what loses the game on time, at 40/1 by 49 Elo and 557 timeouts to none.
        if scaled_time < 1000 && movestogo == 0 {
            mtg = (scaled_time as f64 * 0.05) as i32;
        }

        // Used as a divisor below, so it must stay positive.
        //
        // SATURATING, and that is a bound rather than a style. `wtime` and `winc` are parsed
        // as a full `i64` of milliseconds — upstream's `TimePoint`, with no range on it — so
        // `go wtime 4e18 winc 4e18` reaches `inc * 49` here, which is twenty times what the
        // type holds. Upstream's C++ is undefined there; a release build of this port would
        // WRAP and budget from a negative horizon, and the gate profile's overflow checks
        // turn it into a panic reachable from one `go` line. Saturating is identical for
        // every value in range, so no gated number moves, and the shell clamps the clock at
        // its own boundary as well — see `Limits::MAX_CLOCK_MS`.
        //
        // The two `mtg` terms are formed AT `i64`, not converted after. `mtg` is an `i32`
        // and both edges of that type are reachable from one `go` line: a `movestogo` off
        // the wire arrives unbounded — upstream accepts a negative one and searches — and
        // the sub-second taper above cast `scaled_time * 0.05`, which a negative clock
        // inside `MAX_CLOCK_MS` drove past `i32::MIN`, where Rust's float cast saturates.
        // `mtg - 1` then panicked under the gate profile on both. The floor on `scaled_time`
        // closes the second of those — the taper can no longer see a negative — and leaves
        // the first, since `movestogo` reaches `i32::MIN` without the taper's help. Widening
        // the subtraction
        // costs nothing — the conversion happens either way — and is EXACTLY equal for
        // every `i32`, so upstream's behaviour on both inputs is kept rather than corrected.
        let time_left = time
            .saturating_add(inc.saturating_mul(i64::from(mtg) - 1))
            .saturating_sub(move_overhead.saturating_mul(2 + i64::from(mtg)))
            .max(1);

        let (mut opt_scale, max_scale);
        if movestogo == 0 {
            // x basetime (+ z increment).
            if self.original_time_adjust < 0.0 {
                // In milliseconds, as the constants are. Under `nodestime` `time_left` is a node
                // count, and its logarithm raised every optimum of the game by
                // `0.3272 * log10(npmsec)` until upstream a5b0d449b divided it back.
                self.original_time_adjust =
                    0.3272 * (time_left as f64 / scale_factor as f64).log10() - 0.4141;
            }

            let log_time_in_sec = (scaled_time as f64 / 1000.0).log10();
            let opt_constant = (0.002_986_9 + 0.000_335_54 * log_time_in_sec).min(0.004_905);
            let max_constant = (3.3744 + 3.0608 * log_time_in_sec).max(3.1441);

            // A healthy increment can push `time_left` past the time actually available for
            // this move, so cap against the clock as well as against the formula.
            opt_scale = (0.012_112 + (f64::from(ply.get()) + 3.22713).powf(0.46866) * opt_constant)
                .min(0.19404 * time as f64 / time_left as f64)
                * self.original_time_adjust;
            max_scale = 6.873f64.min(max_constant + f64::from(ply.get()) / 12.352);
        } else {
            // x moves in y seconds (+ z increment).
            opt_scale = ((0.88 + f64::from(ply.get()) / 116.4) / f64::from(mtg))
                .min(0.88 * time as f64 / time_left as f64);
            max_scale = 1.3 + 0.11 * f64::from(mtg);
        }

        // Spend less when BEHIND on the clock, in proportion to how far behind. The factor
        // is one when ahead and falls toward 0.1 as the deficit approaches the whole clock,
        // so the side in trouble plays faster and stops converting a time deficit into a
        // lost game.
        //
        // Two controls are excluded, and upstream says plainly that neither exclusion is
        // optional. Under `nodestime` the opponent's budget is not derivable -- the number
        // on their clock is milliseconds and ours is nodes, so the difference means nothing.
        // And on the LAST move of a cycle the opponent's clock may already carry the next
        // cycle's increment while ours does not, which reads as a deficit that is not one
        // and hurries the move that can least afford it.
        if !self.use_nodes_time && movestogo != 1 {
            // Signed, and read back through `i64` rather than the `u64` the field holds: a
            // negative clock is a real state here -- see the `time` binding above -- and the
            // whole content of this term is the sign of a difference.
            let ours = time as f64;
            let theirs = limits.time[(!us).index()].map_or(0, |t| t as i64) as f64;
            let time_advantage = (ours - theirs) / (1.0 + ours + theirs);
            opt_scale *= 1.0 + 0.9 * time_advantage.min(0.0);
        }

        self.optimum = (opt_scale * time_left as f64).max(1.0) as i64;
        self.maximum = (self.optimum as f64)
            .max((0.8097 * time as f64 - move_overhead as f64).min(max_scale * self.optimum as f64))
            as i64;

        // A ponder hit inherits the thinking already done, so the move can afford to plan
        // for longer than it would if every millisecond had to come out of its own clock.
        if opts.ponder {
            self.optimum += self.optimum / 4;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits_with_clock(ms: u64, inc: u64, mtg: Option<u32>) -> Limits {
        Limits {
            time: [Some(ms), Some(ms)],
            inc: [inc, inc],
            moves_to_go: mtg,
            start: Some(Instant::now()),
            ..Limits::default()
        }
    }

    fn budget(ms: u64, inc: u64, mtg: Option<u32>, ply: GamePly) -> TimeBudget {
        let mut l = limits_with_clock(ms, inc, mtg);
        let mut tm = TimeManagement::default();
        tm.init(&mut l, Color::White, ply, &SearchOptions::default());
        tm.budget()
    }

    /// A clock for the OTHER side still has to leave both bounds readable.
    ///
    /// `go depth 3 btime 1000` with White to move takes init's no-clock path, and
    /// `uses_time_management` is true for it — a clock on either side is the whole test — so
    /// `check_time` reads both bounds on every call. A bound this path does not write is the
    /// previous move's, and one below the elapsed count stops the search at once.
    ///
    /// A pure function, as every reproducer in this class must be.
    #[test]
    fn a_clock_for_the_other_side_leaves_both_bounds_unbounded() {
        let mut limits = Limits {
            time: [None, Some(1000)],
            depth: Some(3),
            start: Some(Instant::now()),
            ..Limits::default()
        };
        assert!(limits.uses_time_management(), "the readers below are live for this go line");

        let mut tm = TimeManagement::default();
        tm.init(&mut limits, Color::White, GamePly::new(1), &SearchOptions::default());
        let b = tm.budget();
        assert_eq!(b.optimum(), Elapsed::new(TimeManagement::NO_BOUND));
        assert_eq!(b.maximum(), Elapsed::new(TimeManagement::NO_BOUND));

        // And a bound left over from a move that DID have a clock is not inherited.
        let mut clocked = limits_with_clock(60_000, 0, None);
        tm.init(&mut clocked, Color::White, GamePly::new(20), &SearchOptions::default());
        assert!(tm.budget().maximum() < Elapsed::new(TimeManagement::NO_BOUND));
        tm.init(&mut limits, Color::White, GamePly::new(21), &SearchOptions::default());
        assert_eq!(tm.budget().maximum(), Elapsed::new(TimeManagement::NO_BOUND));
    }

    /// A clock DEFICIT spends less; a clock surplus spends no more.
    ///
    /// The term is one-sided by construction — `min(advantage, 0)` — so the engine hurries
    /// when behind and never dawdles when ahead. The cyclic exemption is the half that is
    /// easy to drop: on the last move before the control the opponent's clock may already
    /// carry the next cycle's increment while ours does not, so the deficit it reports is an
    /// artefact and hurrying for it is what loses the game.
    ///
    /// A pure function, as every reproducer in this class must be.
    #[test]
    fn a_clock_deficit_lowers_the_budget_and_a_surplus_does_not_raise_it() {
        let plan = |ours: u64, theirs: u64, mtg: Option<u32>| {
            let mut l = Limits {
                time: [Some(ours), Some(theirs)],
                moves_to_go: mtg,
                start: Some(Instant::now()),
                ..Limits::default()
            };
            let mut tm = TimeManagement::default();
            tm.init(&mut l, Color::White, GamePly::new(20), &SearchOptions::default());
            tm.budget().optimum()
        };

        let level = plan(60_000, 60_000, None);
        assert!(plan(60_000, 240_000, None) < level, "a deficit must spend less");
        assert_eq!(plan(60_000, 10_000, None), level, "a surplus must not spend more");

        // movestogo 1 is exempt, and movestogo 2 -- one move earlier in the same control --
        // is not, which is what makes the exemption the condition and not the branch.
        assert_eq!(plan(60_000, 240_000, Some(1)), plan(60_000, 60_000, Some(1)));
        assert!(plan(60_000, 240_000, Some(2)) < plan(60_000, 60_000, Some(2)));
    }

    /// `ucinewgame` forgets the game before it: the next one is planned as a first one is.
    ///
    /// The node budget and the time-left factor are computed on a game's first move and kept
    /// to its end, so one that `clear` left would plan the next game from this one's clock.
    /// No golden and no bench plays two games on a clock.
    #[test]
    fn a_new_game_is_planned_as_the_first_one_is() {
        for (nodestime, mtg) in [(0, None), (600, None), (600, Some(40))] {
            let opts = SearchOptions { nodestime, ..SearchOptions::default() };
            let play = |tm: &mut TimeManagement, ms: u64, mtg: Option<u32>| {
                tm.init(&mut limits_with_clock(ms, 0, mtg), Color::White, GamePly::new(1), &opts);
                (tm.budget().optimum(), tm.budget().maximum())
            };
            let first = play(&mut TimeManagement::default(), 10_000, mtg);

            let mut tm = TimeManagement::default();
            play(&mut tm, 600_000, mtg.map(|m| m / 2));
            let mut kept = tm;
            assert_ne!(play(&mut kept, 10_000, mtg), first, "the first game must leave a mark");

            tm.clear();
            assert_eq!(play(&mut tm, 10_000, mtg), first, "nodestime {nodestime}, {mtg:?}");
        }
    }

    /// A cyclic control refills the NODE budget when the cycle rolls over.
    ///
    /// Under `nodestime` the whole-game budget is derived once, from the first clock. A
    /// cyclic control hands the engine a fresh clock every cycle and the node budget is the
    /// only thing that would not hear about it, so without a refill every cycle after the
    /// first is played out of the first one's nodes. The signal is `movestogo` going back
    /// UP: within a cycle it counts down.
    ///
    /// A pure function, as every reproducer in this class must be.
    #[test]
    fn a_new_cycle_refills_the_node_budget_under_nodestime() {
        const NPMSEC: i64 = 600;
        const CLOCK: i64 = 60_000;
        let opts = SearchOptions { nodestime: NPMSEC as u64, ..SearchOptions::default() };
        let go = |tm: &mut TimeManagement, mtg: u32| {
            let mut l = Limits {
                time: [Some(CLOCK as u64), Some(CLOCK as u64)],
                moves_to_go: Some(mtg),
                start: Some(Instant::now()),
                ..Limits::default()
            };
            tm.init(&mut l, Color::White, GamePly::new(1), &opts);
        };

        let mut tm = TimeManagement::default();
        go(&mut tm, 40);
        assert_eq!(tm.available_nodes, NPMSEC * CLOCK, "the game budget is the clock, in nodes");

        tm.advance_nodes_time(NPMSEC * CLOCK / 2);
        go(&mut tm, 39);
        assert_eq!(tm.available_nodes, NPMSEC * CLOCK / 2, "a countdown adds nothing");

        go(&mut tm, 40);
        assert_eq!(
            tm.available_nodes,
            NPMSEC * CLOCK / 2 + NPMSEC * CLOCK,
            "the rollover is worth one cycle"
        );

        // And `ucinewgame` forgets the boundary as well as the budget, so the first move of
        // the next game cannot read the last move of this one as a rollover.
        tm.clear();
        assert_eq!(tm.previous_moves_to_go, 0);
    }

    /// A node budget spent down to nothing still budgets a move rather than infinity.
    ///
    /// Under `nodestime` the clock IS the node budget, so once `available_nodes` falls below
    /// `nodestime` the division that scales it back into milliseconds reaches zero. Zero then
    /// reaches `log10`, which is negative infinity; it carries through `opt_constant` into an
    /// `opt_scale` of negative infinity, and `original_time_adjust` is NEGATIVE on a short
    /// clock, so the product is POSITIVE infinity. Upstream's C++ is undefined at the cast
    /// that follows. Rust's float cast saturates instead, so this port budgeted `i64::MAX`
    /// nodes for one move — a different wrong answer to the same defect.
    ///
    /// Both halves are needed and neither is contrived: the short clock is what keeps
    /// `original_time_adjust` below zero, and spending the budget out is what upstream's own
    /// report describes. Reached through the public API only, and a pure function, as every
    /// reproducer in this class must be.
    #[test]
    fn an_exhausted_node_budget_still_budgets_a_move() {
        let opts = SearchOptions { nodestime: 600, ..SearchOptions::default() };
        let mut tm = TimeManagement::default();

        // Move one, on a clock short enough that `original_time_adjust` comes out negative
        // and stays that way -- it is recomputed for as long as it is below zero.
        let mut l = limits_with_clock(1, 0, None);
        tm.init(&mut l, Color::White, GamePly::new(1), &opts);
        assert!(tm.original_time_adjust < 0.0, "the short clock keeps the factor negative");

        // Spend the whole game budget, which is the state upstream's report describes.
        tm.advance_nodes_time(i64::MAX / 2);
        assert_eq!(tm.available_nodes, 0, "the budget is out");

        let mut l = limits_with_clock(1, 0, None);
        tm.init(&mut l, Color::White, GamePly::new(2), &opts);
        let b = tm.budget();
        assert!(b.optimum().get() >= 1, "a move must still be budgeted, got {b:?}");
        assert!(
            b.optimum() < Elapsed::new(TimeManagement::NO_BOUND),
            "an exhausted budget must not read as an unbounded one: {b:?}"
        );
        assert!(b.optimum() <= b.maximum(), "{b:?}");
    }

    /// A cyclic control keeps the horizon it named, where a sudden-death clock tapers.
    ///
    /// Under a second the taper overwrote `mtg` with a count derived from the CLOCK, so the
    /// horizon a cyclic control stated was discarded and every `movestogo` budgeted the
    /// same. That is the defect in one line: with 400 ms left, five moves to play and forty
    /// moves to play were planned identically, and the forty-move case times out.
    ///
    /// A pure function, as every reproducer in this class must be.
    #[test]
    fn a_sub_second_cyclic_control_keeps_its_stated_horizon() {
        // Sub-second, so the taper is live, and far enough under that it undercuts both
        // horizons: 400 ms tapers to 20, between the five and the forty.
        let few = budget(400, 0, Some(5), GamePly::new(20));
        let many = budget(400, 0, Some(40), GamePly::new(20));
        assert_ne!(few.optimum(), many.optimum(), "the stated horizon must reach the budget");
        assert!(
            many.optimum() < few.optimum(),
            "forty moves to pay for must budget less per move than five: {many:?} {few:?}"
        );

        // The taper still applies where no horizon was stated -- this narrows the branch
        // rather than removing it.
        let tapered = budget(400, 0, None, GamePly::new(20));
        let ample = budget(60_000, 0, None, GamePly::new(20));
        assert!(tapered.optimum() < ample.optimum(), "{tapered:?} {ample:?}");
    }

    /// A negative clock, and an extreme `movestogo`, reach the same subtraction.
    ///
    /// Pure functions both: the reproducer is one `go` line, and driving the binary with it
    /// is the class of test that has taken this box down. Red before the widening — the
    /// gate profile panicked at `mtg - 1`, where a release build wrapped and budgeted from
    /// a horizon that means nothing.
    #[test]
    fn an_extreme_horizon_does_not_panic_the_time_manager() {
        // `movestogo` is parsed as an `i32` and upstream accepts every value of one.
        for mtg in [i32::MIN, -5, 0, 1, 50, i32::MAX] {
            let b = budget(60_000, 0, Some(mtg as u32), GamePly::new(20));
            assert!(b.optimum().get() >= 1, "mtg {mtg} budgeted {b:?}");
        }

        // A negative clock is a state `clamp_clock` deliberately keeps, and the sub-second
        // taper turns a large one into an `mtg` at the bottom of the type.
        for ms in [-100_000_000_000i64, -1_000, -1] {
            let mut l = Limits {
                time: [Some(ms as u64), Some(ms as u64)],
                start: Some(Instant::now()),
                ..Limits::default()
            };
            let mut tm = TimeManagement::default();
            tm.init(&mut l, Color::White, GamePly::new(20), &SearchOptions::default());
            assert!(tm.budget().optimum().get() >= 1, "clock {ms} budgeted nothing");
        }
    }

    #[test]
    fn no_clock_leaves_the_bounds_unbounded() {
        let mut l = Limits { depth: Some(10), start: Some(Instant::now()), ..Limits::default() };
        let mut tm = TimeManagement::default();
        tm.init(&mut l, Color::White, GamePly::new(0), &SearchOptions::default());
        // `go depth` is not bounded by the clock, so no reader consults these -- and they
        // still say "no bound" rather than "stop now", because the one thing a reader must
        // never find here is a budget that has already run out.
        assert!(!l.uses_time_management());
        assert_eq!(tm.budget().optimum().get(), TimeManagement::NO_BOUND);
    }

    #[test]
    fn the_budget_never_exceeds_the_clock() {
        for ms in [10u64, 100, 1000, 60_000, 3_600_000] {
            for inc in [0u64, 100, 1000] {
                let b = budget(ms, inc, None, GamePly::new(20));
                assert!(b.maximum().get() <= ms as i64, "budget {b:?} exceeds a {ms} ms clock");
                assert!(b.optimum().get() <= b.maximum().get());
            }
        }
    }

    /// A clock a GUI can send and the arithmetic cannot hold.
    ///
    /// `wtime` and `winc` are parsed as a full unbounded `i64` of milliseconds, exactly as
    /// upstream parses its `TimePoint` — so `go wtime 4e18 winc 4e18` reaches `time + inc *
    /// (mtg - 1)` below with `mtg` at 50, and `4e18 * 49` is twenty times what an `i64`
    /// holds. In release that WRAPS and the budget is computed from a negative `time_left`;
    /// under the gate profile's `overflow-checks` it is a panic, which is what this asserts
    /// against. Driven as a pure function rather than through the engine, because a
    /// reproducer that reaches option parsing is how this box has been taken down twice.
    #[test]
    fn an_enormous_clock_does_not_overflow_the_horizon() {
        let huge = 4_000_000_000_000_000_000u64;
        for inc in [0u64, 1000, huge] {
            for mtg in [None, Some(1u32), Some(50)] {
                let b = budget(huge, inc, mtg, GamePly::new(20));
                assert!(
                    b.optimum().get() >= 1 && b.maximum().get() >= b.optimum().get(),
                    "clock {huge} inc {inc} mtg {mtg:?} produced {b:?}"
                );
            }
        }
    }

    #[test]
    fn a_short_clock_still_yields_a_positive_budget() {
        // Under the overhead the budget must not become zero, or the engine forfeits by
        // making no move at all.
        assert!(budget(5, 0, None, GamePly::new(20)).maximum().get() >= 1);
    }

    #[test]
    fn a_known_move_quota_spends_a_larger_share_than_sudden_death() {
        assert!(
            budget(60_000, 0, Some(5), GamePly::new(20)).optimum().get()
                > budget(60_000, 0, None, GamePly::new(20)).optimum().get()
        );
    }

    #[test]
    fn an_increment_raises_the_per_move_budget() {
        assert!(
            budget(60_000, 1000, None, GamePly::new(20)).optimum().get()
                > budget(60_000, 0, None, GamePly::new(20)).optimum().get()
        );
    }

    #[test]
    fn pondering_raises_the_optimum_by_a_quarter() {
        let mut l = limits_with_clock(60_000, 0, None);
        let mut tm = TimeManagement::default();
        let plain = SearchOptions::default();
        tm.init(&mut l, Color::White, GamePly::new(20), &plain);
        let without = tm.budget().optimum().get();

        let mut l = limits_with_clock(60_000, 0, None);
        let mut tm = TimeManagement::default();
        tm.init(&mut l, Color::White, GamePly::new(20), &SearchOptions { ponder: true, ..plain });
        assert_eq!(tm.budget().optimum().get(), without + without / 4);
    }

    #[test]
    fn nodestime_converts_the_whole_clock_into_nodes() {
        let mut l = limits_with_clock(60_000, 100, None);
        let mut tm = TimeManagement::default();
        let opts = SearchOptions { nodestime: 600, ..SearchOptions::default() };
        tm.init(&mut l, Color::White, GamePly::new(20), &opts);

        assert!(tm.uses_nodes_time());
        assert!(tm.budget().counts_nodes());
        // The clock became a node budget at the declared rate, and the increment with it.
        assert_eq!(l.time[Color::White.index()], Some(600 * 60_000));
        assert_eq!(l.inc[Color::White.index()], 600 * 100);
        assert_eq!(l.npmsec, 600);
    }

    /// `movetime` is measured against the same clock as everything else, so it converts too.
    ///
    /// `check_time` compares `movetime` against an elapsed count that IS nodes under
    /// `nodestime`, so an unconverted millisecond figure would make `go movetime 1000` stop
    /// after a thousand nodes.
    #[test]
    fn nodestime_converts_movetime_as_well() {
        let opts = SearchOptions { nodestime: 600, ..SearchOptions::default() };

        let mut l = limits_with_clock(60_000, 100, None);
        l.move_time = Some(1000);
        TimeManagement::default().init(&mut l, Color::White, GamePly::new(20), &opts);
        assert_eq!(l.move_time, Some(600 * 1000));

        // And on the path that takes the no-clock return, where `movetime` is the only
        // bound the search has.
        let mut bare =
            Limits { move_time: Some(1000), start: Some(Instant::now()), ..Limits::default() };
        TimeManagement::default().init(&mut bare, Color::White, GamePly::new(20), &opts);
        assert_eq!(bare.move_time, Some(600 * 1000));

        // Without `nodestime` it stays milliseconds.
        let mut plain =
            Limits { move_time: Some(1000), start: Some(Instant::now()), ..Limits::default() };
        TimeManagement::default().init(
            &mut plain,
            Color::White,
            GamePly::new(20),
            &SearchOptions::default(),
        );
        assert_eq!(plain.move_time, Some(1000));
    }

    #[test]
    fn the_node_budget_is_spent_across_moves() {
        let mut l = limits_with_clock(1000, 0, None);
        let mut tm = TimeManagement::default();
        let opts = SearchOptions { nodestime: 600, ..SearchOptions::default() };
        tm.init(&mut l, Color::White, GamePly::new(0), &opts);
        let first = tm.budget().optimum().get();

        tm.advance_nodes_time(500_000);
        let mut l = limits_with_clock(1000, 0, None);
        tm.init(&mut l, Color::White, GamePly::new(2), &opts);
        // Half the game's nodes are gone, so the next move plans for less.
        assert!(tm.budget().optimum().get() < first, "spending nodes must shrink the next budget");
    }

    /// The factor is a function of the clock, so counting that clock in nodes must not move it.
    #[test]
    fn nodestime_leaves_the_time_adjust_factor_where_milliseconds_put_it() {
        let factor = |nodestime| {
            let mut tm = TimeManagement::default();
            let opts = SearchOptions { nodestime, ..SearchOptions::default() };
            let mut l = limits_with_clock(60_000, 100, None);
            tm.init(&mut l, Color::White, GamePly::new(0), &opts);
            tm.original_time_adjust
        };
        assert!((factor(600) - factor(0)).abs() < 1e-12);
    }

    #[test]
    fn the_time_adjust_factor_is_fixed_on_the_first_move() {
        let mut tm = TimeManagement::default();
        let opts = SearchOptions::default();
        let mut l = limits_with_clock(600_000, 0, None);
        tm.init(&mut l, Color::White, GamePly::new(0), &opts);
        let fixed = tm.original_time_adjust;

        // A later move with far less clock keeps the factor the game opened with.
        let mut l = limits_with_clock(1_000, 0, None);
        tm.init(&mut l, Color::White, GamePly::new(60), &opts);
        assert!((tm.original_time_adjust - fixed).abs() < f64::EPSILON);

        tm.clear();
        let mut l = limits_with_clock(1_000, 0, None);
        tm.init(&mut l, Color::White, GamePly::new(0), &opts);
        assert!(
            (tm.original_time_adjust - fixed).abs() > f64::EPSILON,
            "ucinewgame must re-derive the factor"
        );
    }
}
