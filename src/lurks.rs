//! Findings about lurking: playing away from the team to come from where nobody expects it. When a
//! player was lurking, how it ended, and why: noise, being seen, angles, or timing. The rules are in
//! `docs/findings.md`.

use crate::{
    fights::{agent, off, watches, Fight},
    finding::{line, lines, seconds, Finding, Mark, Reason, Tone, Topic},
    ground::units,
    habits::{alive_before, alone_since},
    lurk::{grid, impact, loud, Impact, Lurk, FINE_MS, NOISE_MS, SPOTTED_MS, STEPS},
    model::{position, Id, Point},
    noise::{Kind as Noise, Sound, EARSHOT},
    play::Play,
    story::{team, Kind, Moment, Story},
    watch::{Watch, FRESH_MS, HALF_VIEW_DEG},
};

/// How often it is checked whether a player is lurking. A multiple of the 125 ms every upload keeps.
const STEP_MS: i64 = 1000;
/// A lurker is at least this long a walk from every teammate, in units.
const APART: f64 = 2000.0;
/// Teammates this close, or linked by others who are, make up one group.
const TOGETHER: f64 = 1500.0;
/// Reaching the group past the lurker is this much further than going straight. Less, and the
/// player is on the team's own way, only later.
const DETOUR: f64 = 1500.0;
/// Someone still this close to where the round started hasn't gone anywhere.
const OUT: f64 = 1000.0;
/// How much further than the lurker enemies must have come for a defender to be behind them.
const PAST: f64 = 1000.0;
/// Coming back to the team for this long ends a lurk. Shorter ones than `SHORTEST_MS` aren't one.
const PAUSE_MS: i64 = 3000;
const SHORTEST_MS: i64 = 8000;
/// A kill this soon after leaving the team isn't the lurk's yet.
const SETTLED_MS: i64 = 3000;
/// A kill this soon after coming back is still the lurk's.
const AFTER_MS: i64 = 3000;
/// Steps this close together are one run.
const RUN_GAP_MS: i64 = 600;
/// Turning from at least `HALF_VIEW_DEG` away to this close is turning to face a sound.
const FACING_DEG: f64 = 20.0;
/// The killer already aimed this close to where the player came into view.
const READY_DEG: f64 = 10.0;
/// Shots closer than this to a fight are part of it.
const SHOT_MS: i64 = 1000;
/// An enemy who fired or was hit this recently wasn't listening for steps.
const BUSY_MS: i64 = 2000;
const BEFORE_FIGHT_MS: i64 = 2000;
/// Being on the enemy's screen this long before seeing them is being seen first.
const SEEN_FIRST_MS: i64 = 200;
/// Speeds with a rifle, in units per millisecond.
const RUN: f64 = 0.54;
const WALK: f64 = 0.33;
/// Nobody this far away hears steps, by the largest published guess, in units.
const SAFE: f64 = 5000.0;
/// This many teammates lost while the lurker did nothing makes a lurk late.
const LOST_MATES: usize = 2;
/// Walking where running was safe is worth a mention from this much lost time.
const WASTED_MS: i64 = 2000;

fn side<'a>(watch: &Watch, story: &'a Story, id: Id) -> Option<&'a str> {
    Some(story.sides.get(team(watch.input, id))?.as_str())
}

fn enemies(watch: &Watch, story: &Story, id: Id, t: i64) -> Vec<Id> {
    let mine = team(watch.input, id);
    let mut all: Vec<_> = alive_before(story, t).into_iter().collect();
    all.retain(|&other| team(watch.input, other) != mine);
    all
}

fn at(watch: &Watch, id: Id, t: i64) -> Point {
    position(&watch.input.tracks[&id], t)
}

fn head(watch: &Watch, id: Id, t: i64) -> Point {
    watch.input.stances.head(&watch.input.tracks[&id], t)
}

/// Whether every living teammate is a long walk away, and there is one.
fn apart(watch: &Watch, story: &Story, id: Id, t: i64) -> bool {
    let Some(here) = watch.place(id, t) else {
        return false;
    };
    let mates = watch.mates(story, id, t);
    let near = watch.ground.within([here], APART);
    let close = |&mate: &Id| watch.place(mate, t).is_none_or(|p| near.contains_key(&p));
    !mates.is_empty() && !mates.iter().any(close)
}

/// The largest set of teammates who are together.
fn group(watch: &Watch, mates: &[Id], t: i64) -> Vec<Id> {
    let mut left = mates.to_vec();
    let mut largest = Vec::new();
    while let Some(first) = left.pop() {
        let mut group = vec![first];
        let mut next = 0;
        while next < group.len() {
            let centre = at(watch, group[next], t);
            let near = |id: &Id| units(at(watch, *id, t), centre) <= TOGETHER;
            let (near, far) = left.into_iter().partition(near);
            group.extend::<Vec<_>>(near);
            left = far;
            next += 1;
        }
        if group.len() > largest.len() {
            largest = group;
        }
    }
    largest
}

/// Whether a player who is apart from the team is also somewhere else than on its way.
fn starts(watch: &Watch, story: &Story, id: Id, t: i64) -> Option<bool> {
    let mates = watch.mates(story, id, t);
    let group = group(watch, &mates, t);
    if group.len() < 2 || group.len() * 2 < mates.len() {
        return Some(false);
    }
    let here = watch.place(id, t)?;
    let side = side(watch, story, id)?;
    let own = watch.start_walks(side)?;
    let mine = *own.get(&here)?;
    if mine < OUT {
        return Some(false);
    }
    if side == "defense" {
        // A defender alone on a site is holding it. Lurking is getting behind the attackers.
        let theirs = watch.start_walks("attack")?;
        let line = theirs.get(&here)? + PAST;
        let foes = enemies(watch, story, id, t);
        let past = |&&foe: &&Id| {
            let far = watch.place(foe, t).and_then(|place| theirs.get(&place));
            far.is_some_and(|&far| far > line)
        };
        if foes.is_empty() || foes.iter().filter(past).count() * 2 < foes.len() {
            return Some(false);
        }
    } else if story
        .moments
        .iter()
        .any(|m| m.kind == Kind::Plant && m.t <= t)
    {
        // Attackers spread out to hold a planted spike.
        return Some(false);
    }
    let walk = watch.ground.within([here], f64::INFINITY);
    let (far, place) = group
        .iter()
        .filter_map(|&mate| {
            let place = watch.place(mate, t)?;
            Some((*walk.get(&place)?, place))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    Some(mine + far - own.get(&place)? >= DETOUR)
}

/// Every lurk of the match, by round and player.
pub fn detect<'a>(watch: &Watch, stories: &'a [Story]) -> Vec<Lurk<'a>> {
    let mut found = Vec::new();
    for story in stories {
        for &player in &story.present {
            let death = |m: &&Moment| m.is_death() && m.victim == Some(player);
            let died = story.moments.iter().find(death).map(|m| m.t);
            let end = died.unwrap_or(story.end).min(story.end);
            let mut add = |from: i64, to: i64| {
                if to - from >= SHORTEST_MS {
                    found.push(Lurk {
                        story,
                        player,
                        from,
                        to,
                    });
                }
            };
            let mut going: Option<(i64, i64)> = None;
            for t in grid(story.live + 1, end - 1, STEP_MS) {
                if apart(watch, story, player, t) {
                    if let Some((_, last)) = &mut going {
                        *last = t;
                    } else if starts(watch, story, player, t) == Some(true) {
                        going = Some((t, t));
                    }
                } else if let Some((from, last)) = going.filter(|&(_, last)| t - last > PAUSE_MS) {
                    add(from, last);
                    going = None;
                }
            }
            if let Some((from, _)) = going {
                add(from, end);
            }
        }
    }
    found
}

/// Sounds as stretches of time: how long an enemy could hear the player.
fn length(sounds: &[Sound]) -> i64 {
    let gaps = sounds.windows(2).map(|pair| pair[1].t - pair[0].t);
    RUN_GAP_MS / 2 + gaps.map(|gap| gap.min(RUN_GAP_MS)).sum::<i64>()
}

/// What the player was heard doing: "running and jumping".
fn doing(sounds: &[Sound]) -> String {
    let has = |kind| sounds.iter().any(|s| s.kind == kind);
    let jumped = has(Noise::Jump) || has(Noise::Land);
    let names = [
        (has(Noise::Step), "running"),
        (jumped, "jumping"),
        (has(Noise::Ability), "using an ability"),
    ];
    let names: Vec<_> = names.iter().filter(|n| n.0).map(|n| n.1).collect();
    match names.split_last() {
        Some((last, [])) => (*last).into(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

struct Told<'a, 'b, 'c> {
    watch: &'a mut Watch<'b>,
    lurk: &'a Lurk<'c>,
    fights: &'a [Fight<'c>],
}

/// What the enemy who ended a lurk could hear of it.
struct Heard {
    sounds: Vec<Sound>,
    /// They had a fight of their own, so they weren't listening.
    busy: bool,
    /// How far the enemy turned towards the player before seeing them, if they did.
    turned: Option<f64>,
}

impl Told<'_, '_, '_> {
    fn name(&self, id: Id) -> String {
        agent(self.watch.input, id)
    }

    fn mine(&self, text: String) -> Reason {
        Reason {
            player: Some(self.lurk.player),
            text,
        }
    }

    fn busy(&self, id: Id, t: i64) -> bool {
        let input = self.watch.input;
        let recent = t - BUSY_MS..t;
        let me = self.lurk.player;
        input
            .shots
            .iter()
            .any(|s| s.shooter == Some(id) && recent.contains(&s.t))
            || input
                .damage
                .iter()
                .any(|d| d.victim == id && d.attacker != me && recent.contains(&d.t))
    }

    /// The player's walk between two times, split where it goes from quiet to loud.
    fn walk(&self, from: i64, to: i64) -> Vec<Mark> {
        let player = self.lurk.player;
        let noise = self.watch.input.noise;
        let mut parts: Vec<(&'static str, Vec<Point>)> = Vec::new();
        for t in grid(from, to, FINE_MS) {
            let point = head(self.watch, player, t);
            let steps = noise.between(player, t - FINE_MS, t + FINE_MS);
            let feet = |s: &Sound| !matches!(s.kind, Noise::Ability | Noise::Shot);
            let state = if steps.iter().any(feet) {
                "loud"
            } else {
                "quiet"
            };
            match parts.last_mut() {
                Some((last, points)) if *last == state => points.push(point),
                Some((_, points)) => {
                    points.push(point);
                    parts.push((state, vec![point]));
                }
                None => parts.push((state, vec![point])),
            }
        }
        let mark = |(state, mut points): (&'static str, Vec<Point>)| {
            // Standing still adds nothing to a line.
            points.dedup_by(|a, b| units(*a, *b) < 25.0);
            (points.len() > 1).then_some(Mark::Path {
                points,
                state,
                player,
            })
        };
        parts.into_iter().filter_map(mark).collect()
    }

    fn spot(&self, id: Id, at: Point) -> Mark {
        let state = if id == self.lurk.player {
            "stood"
        } else {
            "enemy"
        };
        Mark::Spot {
            at,
            state,
            player: Some(id),
        }
    }

    /// What an enemy could hear of the lurk before they met the player at `t`. `None` if it was too
    /// little to notice.
    fn heard(&self, by: Id, t: i64) -> Option<Heard> {
        let (watch, me) = (&*self.watch, self.lurk.player);
        let from = self.lurk.story.live.max(t - NOISE_MS);
        let sounds = watch.input.noise.heard(watch.input, me, by, from, t);
        if !loud(&sounds) {
            return None;
        }
        let busy = self.busy(by, t);
        let facing = |t: i64| off(watch.eye(by, t)?, head(watch, me, t));
        let turned = match (facing(sounds[0].at()), facing(t)) {
            (Some(before), Some(now)) if before >= HALF_VIEW_DEG && now <= FACING_DEG => {
                Some(before - now)
            }
            _ => None,
        };
        Some(Heard {
            sounds,
            busy,
            turned,
        })
    }

    /// The last time before `t` that an enemy had the player in view long enough to tell others.
    fn spotted(&self, t: i64) -> Option<(i64, Id)> {
        let (watch, me) = (&*self.watch, self.lurk.player);
        let from = self.lurk.from.max(t - NOISE_MS);
        let until = t - BEFORE_FIGHT_MS;
        let foes = enemies(watch, self.lurk.story, me, t).into_iter();
        foes.filter_map(|foe| {
            let alive = |t: i64| alive_before(self.lurk.story, t).contains(&foe);
            let seen: Vec<_> = grid(from, until, FINE_MS)
                .filter(|&t| alive(t) && watches(watch, foe, me, t))
                .collect();
            (seen.len() as i64 * FINE_MS >= SPOTTED_MS).then(|| (*seen.last().unwrap(), foe))
        })
        .max()
    }

    /// Time lost walking while every enemy was too far away to hear anything.
    fn wasted(&self) -> i64 {
        let (watch, me) = (&*self.watch, self.lurk.player);
        let slow = grid(self.lurk.from + FINE_MS, self.lurk.to, FINE_MS).filter(|&t| {
            let here = at(watch, me, t);
            let moved = units(at(watch, me, t - FINE_MS), here) / FINE_MS as f64;
            let foes = enemies(watch, self.lurk.story, me, t);
            (WALK * 0.7..WALK * 1.3).contains(&moved)
                && foes
                    .iter()
                    .all(|&foe| units(at(watch, foe, t), here) > SAFE)
        });
        let walked = slow.count() as i64 * FINE_MS;
        (walked as f64 * (1.0 - WALK / RUN)) as i64
    }

    fn base(&self, kind: &'static str, tone: Tone, t: i64) -> Finding {
        let lurk = self.lurk;
        Finding {
            kind,
            topic: Topic::Choice,
            tone,
            player: lurk.player,
            opponent: None,
            round: Some(lurk.story.number),
            duel: None,
            t,
            until: Some(lurk.to),
            severity: 0.0,
            title: String::new(),
            detail: String::new(),
            better: None,
            reasons: Vec::new(),
            numbers: vec![
                ("lurk_from_ms", lurk.from as f64),
                ("lurk_ms", (lurk.to - lurk.from) as f64),
            ],
            marks: Vec::new(),
        }
    }

    /// The lurk ended with the player dying, without a kill to show for it.
    fn lost(&mut self, death: &Moment, killer: Id) -> Finding {
        let me = self.lurk.player;
        let who = self.name(killer);
        let fight = self
            .fights
            .iter()
            .find(|f| f.died && f.player == me && f.opponent == killer && f.end == death.t);
        // The moment either of them first saw the other.
        let theirs = fight.and_then(|f| f.won.as_ref());
        let mine = fight.map(|f| f.first.seen);
        let met = mine.into_iter().chain(theirs.map(|w| w.seen)).min();
        let met = met.unwrap_or(death.t);
        let heard = self.heard(killer, met);
        let mut found = self.base("lurk_caught", Tone::Fix, mine.unwrap_or(death.t));
        found.opponent = Some(killer);
        found.duel = fight.and_then(|f| f.duel);
        found.until = Some(death.t);
        found.marks = self.walk(self.lurk.story.live.max(met - NOISE_MS), met);
        found.title = "Your lurk was caught".into();
        let after = seconds(death.t - self.lurk.from);
        found.detail = format!("{who} killed you {after} into the lurk.");
        found.severity = 0.5;
        let noise = self.watch.input.noise;
        let mut shots = noise.between(me, met - NOISE_MS, met - SHOT_MS).iter();
        let shot = shots.rfind(|s| s.kind == Noise::Shot);
        let spotted = self.spotted(met);
        // Steps give nothing away to a team that already knew.
        let known = shot.is_some() || spotted.is_some();
        match heard {
            Some(heard) if !heard.busy && !known => self.gave_away(&mut found, killer, &heard),
            Some(heard) => {
                let ms = seconds(length(&heard.sounds));
                let text = if heard.busy {
                    format!("could be heard for {ms}, but {who} was busy fighting.")
                } else {
                    format!("could be heard for {ms} as well.")
                };
                found.reasons.push(self.mine(text));
            }
            None if noise.known && !known => {
                found.detail =
                    format!("{who} killed you {after} into the lurk, but not because of noise.");
            }
            None => (),
        }
        if let Some(shot) = shot {
            let text = format!(
                "had fired {} before, which gives your position away.",
                seconds(met - shot.t)
            );
            found.reasons.insert(0, self.mine(text));
            found.better = Some("Once you've fired, rotate or take another route.".into());
        }
        if let Some((seen, foe)) = spotted {
            let text = format!("had already spotted you {} before.", seconds(met - seen));
            found.reasons.insert(
                0,
                Reason {
                    player: Some(foe),
                    text,
                },
            );
            found.numbers.push(("spotted_ms_ago", (met - seen) as f64));
            found.better = Some("Once you're spotted, rotate or take another route.".into());
        }
        if let Some(fight) = fight {
            self.angles(fight, &mut found);
        } else {
            let spot = |id| self.spot(id, head(self.watch, id, met));
            found.marks.extend([spot(me), spot(killer)]);
        }
        found
    }

    /// The killer could hear the player coming.
    fn gave_away(&self, found: &mut Finding, killer: Id, heard: &Heard) {
        let (watch, me) = (&*self.watch, self.lurk.player);
        let sounds = &heard.sounds;
        let far = |s: &Sound| units(at(watch, me, s.at()), at(watch, killer, s.at()));
        let close = sounds.iter().map(far).fold(f64::INFINITY, f64::min) / 100.0;
        let steps = sounds.iter().filter(|s| s.kind == Noise::Step);
        let steps: Vec<_> = steps.copied().collect();
        // What walking the same way would have cost.
        let extra = (length(&steps) as f64 * (RUN / WALK - 1.0)) as i64;
        found.kind = "lurk_heard";
        found.title = "Your lurk was heard".into();
        found.detail = format!(
            "{} could hear you {} for {}, as close as {close:.0} m.",
            self.name(killer),
            doing(sounds),
            seconds(length(sounds))
        );
        found.better = Some(if steps.len() >= STEPS {
            format!("Walk this last part. It takes {} longer.", seconds(extra))
        } else {
            "Stay quiet this close: no jumps, drops or abilities.".into()
        });
        found.severity = if heard.turned.is_some() { 0.7 } else { 0.55 };
        found.numbers.extend([
            ("heard_ms", length(sounds) as f64),
            ("heard_sounds", sounds.len() as f64),
            ("closest_heard_m", close),
            ("walk_costs_ms", extra as f64),
        ]);
        if let Some(turned) = heard.turned {
            found.numbers.push(("killer_turned_deg", turned));
            found.reasons.push(Reason {
                player: Some(killer),
                text: format!("turned {turned:.0}° to face you before you came into view."),
            });
        }
        // Where the noise began, and how far it carried.
        found.marks.extend(sounds.first().map(|sound| Mark::Sound {
            at: at(watch, me, sound.at()),
            radius: EARSHOT,
        }));
    }

    /// How the player looked for enemies as the fight that ended the lurk began.
    fn angles(&mut self, fight: &Fight, found: &mut Finding) {
        let (me, first) = (fight.player, &fight.first);
        let who = self.name(fight.opponent);
        let caught = found.kind == "lurk_caught";
        let angles = self.watch.angles(fight.story, me, first.seen);
        let missed = angles.iter().filter(|a| a.checked.is_none()).count();
        let look = self
            .watch
            .last_look(fight.story, me, first.spot, first.seen, FRESH_MS);
        let theirs = fight.won.as_ref();
        let ready = theirs.is_some_and(|w| w.off <= READY_DEG);
        let early = theirs.map_or(0, |w| first.seen - w.seen);
        if ready {
            found.reasons.push(Reason {
                player: Some(fight.opponent),
                text: "was already holding the angle you peeked.".into(),
            });
            if caught && found.better.is_none() {
                found.better = Some("Peek from another angle, or wait until they turn.".into());
            }
        }
        if early >= SEEN_FIRST_MS {
            found.reasons.push(Reason {
                player: Some(fight.opponent),
                text: format!("saw you {} before you saw them.", seconds(early)),
            });
            if caught && found.better.is_none() {
                found.better = Some("Hug the wall and jiggle peek before you swing.".into());
            }
        }
        if first.off > HALF_VIEW_DEG {
            let text = format!(
                "were looking {:.0}° away from {who}{}.",
                first.off,
                if look.is_none() {
                    ", and hadn't cleared it"
                } else {
                    ""
                }
            );
            found.reasons.push(self.mine(text));
            if caught {
                found.better =
                    Some("Clear this angle first. On a lurk nobody does it for you.".into());
            }
        }
        if missed > 0 {
            let text = format!("left {missed} of {} angles uncleared.", angles.len());
            found.reasons.push(self.mine(text));
            if caught && found.better.is_none() {
                found.better =
                    Some("Clear every angle yourself. On a lurk nobody does it for you.".into());
            }
        }
        found.numbers.extend([
            ("off_deg", first.off),
            ("angles", angles.len() as f64),
            ("unchecked", missed as f64),
        ]);
        if caught {
            found.marks.extend(lines(first.eye.at, &angles, me));
            found.marks.push(line(first.eye.at, first.spot, look, me));
        }
        found.marks.push(self.spot(me, first.eye.at));
        found.marks.push(self.spot(fight.opponent, first.spot));
    }

    /// The lurk got a kill.
    fn worked(&self, kills: &[&Moment]) -> Option<Finding> {
        let (watch, me) = (&*self.watch, self.lurk.player);
        let first = kills.first()?;
        let victim = first.victim?;
        let mut found = self.base("lurk_worked", Tone::Good, first.t);
        let from = self.lurk.story.live.max(first.t - NOISE_MS);
        let heard = watch
            .input
            .noise
            .heard(watch.input, me, victim, from, first.t);
        // From just before the shots, so that they didn't turn the victim round.
        let hits = watch.input.damage.iter();
        let hit = hits
            .filter(|d| d.attacker == me && d.victim == victim && d.t >= first.t - BUSY_MS)
            .map(|d| d.t)
            .min()
            .unwrap_or(first.t);
        let turned = watch
            .eye(victim, hit)
            .and_then(|eye| off(eye, head(watch, me, hit)));
        let unaware = turned.is_some_and(|off| off > HALF_VIEW_DEG);
        let who = self.name(victim);
        let quiet = watch.input.noise.known && !loud(&heard);
        found.opponent = Some(victim);
        found.duel = first.duel;
        found.until = Some(first.t);
        found.title = "Your lurk worked".into();
        found.detail = match (unaware, quiet) {
            (true, true) => format!("You came up quietly and caught {who} facing away."),
            (true, false) => format!("You caught {who} facing away."),
            (false, true) => format!("{who} couldn't hear you coming."),
            (false, false) => format!("You killed {who}."),
        };
        if kills.len() > 1 {
            found.detail = format!("{} {} kills in all.", found.detail, kills.len());
        }
        if watch.input.noise.known && !quiet {
            let ms = seconds(length(&heard));
            found.better = Some(format!(
                "Walk the last part. {who} could hear you for {ms}."
            ));
        }
        found.severity = 0.4 + 0.2 * f64::from(unaware) + 0.1 * (kills.len() - 1).min(2) as f64;
        found.numbers.push(("kills", kills.len() as f64));
        found.numbers.push(("heard_sounds", heard.len() as f64));
        found
            .numbers
            .extend(turned.map(|off| ("victim_off_deg", off)));
        found.marks = self.walk(from, first.t);
        found.marks.push(self.spot(me, head(watch, me, hit)));
        found
            .marks
            .push(self.spot(victim, head(watch, victim, hit)));
        Some(found)
    }

    /// The lurk neither got a kill nor ended in a death.
    fn quiet(&self, impact: &Impact) -> Finding {
        let (watch, lurk, me) = (&*self.watch, self.lurk, self.lurk.player);
        let (input, story) = (watch.input, lurk.story);
        let side = team(input, me);
        let lost = |m: &&Moment| {
            let mate = m
                .victim
                .is_some_and(|id| id != me && team(input, id) == side);
            m.is_death() && mate && (lurk.from..=lurk.to).contains(&m.t)
        };
        let lost: Vec<_> = story.moments.iter().filter(lost).collect();
        let fired = input
            .noise
            .between(me, lurk.from, lurk.to + 1)
            .iter()
            .any(|s| s.kind == Noise::Shot);
        let beaten = story.winner.as_deref().is_some_and(|w| w != side);
        let length = lurk.to - lurk.from;
        let mut found = self.base("lurked", Tone::Info, lurk.from);
        found.marks = self.walk(lurk.from, lurk.to);
        found.numbers.push(("teammates_lost", lost.len() as f64));

        if let Some(first) = impact.pulled.first() {
            let who = self.name(first.enemy);
            found.kind = "lurk_pulled";
            found.tone = Tone::Good;
            found.t = first.t;
            found.opponent = Some(first.enemy);
            found.title = "Your lurk pulled players".into();
            found.detail = match (impact.pulled.len(), first.heard) {
                (1, true) => {
                    format!("{who} could hear you and stayed on your side while your team fought.")
                }
                (1, false) => {
                    format!("{who} saw you and stayed on your side while your team fought.")
                }
                (count, _) => {
                    format!("{count} enemies stayed on your side while your team fought.")
                }
            };
            found.severity = 0.3 + 0.1 * impact.pulled.len() as f64;
            found.marks.push(self.spot(me, head(watch, me, first.t)));
            for pull in &impact.pulled {
                let at = head(watch, pull.enemy, first.t);
                found.marks.push(self.spot(pull.enemy, at));
            }
            return found;
        }
        if lost.len() >= LOST_MATES && !fired && beaten {
            let wasted = self.wasted();
            let enough = lost[LOST_MATES - 1].t;
            found.kind = "lurk_late";
            found.tone = Tone::Fix;
            found.t = enough;
            found.severity = 0.45;
            found.title = "Your lurk came too late".into();
            found.detail = format!(
                "{} teammates died during your lurk, and you never fired.",
                lost.len()
            );
            found.better = Some(if wasted >= WASTED_MS {
                format!(
                    "Run until an enemy could be within {:.0} m. It saves {}.",
                    SAFE / 100.0,
                    seconds(wasted)
                )
            } else {
                "Swing as your team makes contact.".into()
            });
            found.numbers.push(("walked_for_nothing_ms", wasted as f64));
            found.marks.push(self.spot(me, head(watch, me, enough)));
            return found;
        }
        if impact.any() {
            found.tone = Tone::Good;
            found.severity = 0.3;
            found.title = "Your time alone paid off".into();
            found.detail = match impact.kills {
                0 => format!("You dealt {:.0} damage away from your team.", impact.damage),
                1 => "You got a kill away from your team.".into(),
                kills => format!("You got {kills} kills away from your team."),
            };
            return found;
        }
        // The enemy who could hear the most of it.
        let foes = enemies(watch, story, me, lurk.from).into_iter();
        let heard = foes
            .map(|foe| {
                let sounds = input.noise.heard(input, me, foe, lurk.from, lurk.to);
                (sounds.len(), std::cmp::Reverse(foe), sounds)
            })
            .max_by_key(|(count, foe, _)| (*count, *foe))
            .filter(|(.., sounds)| loud(sounds));
        found.title = "You lurked here".into();
        found.detail = match &heard {
            Some((_, foe, sounds)) => format!(
                "{} away from your team. {} could hear you for {}.",
                seconds(length),
                self.name(foe.0),
                seconds(self::length(sounds))
            ),
            None if input.noise.known => {
                format!(
                    "{} away from your team, and nobody heard you.",
                    seconds(length)
                )
            }
            None => format!("{} away from your team.", seconds(length)),
        };
        found.better = heard.is_some().then(|| {
            let far = EARSHOT / 100.0;
            format!("Walk when an enemy could be within {far:.0} m.")
        });
        let ms = heard.map_or(0, |(.., sounds)| self::length(&sounds));
        found.numbers.push(("heard_ms", ms as f64));
        found
    }

    /// Whether the lurk ended because teammates came to the player, who had held that side for them.
    fn joined(&self) -> bool {
        let (watch, lurk, me) = (&*self.watch, self.lurk, self.lurk.player);
        let t = lurk.to + PAUSE_MS;
        if t >= lurk.story.end || !alive_before(lurk.story, t).contains(&me) {
            return false;
        }
        let came = |id: Id| units(at(watch, id, lurk.from), at(watch, id, t));
        let mine = came(me);
        let mates = watch.mates(lurk.story, me, t).into_iter();
        let near = mates.filter(|&id| units(at(watch, id, t), at(watch, me, t)) <= APART);
        // They walked further than the player did to meet them.
        near.map(came).any(|theirs| theirs > 2.0 * mine)
    }

    fn finding(&mut self) -> Option<Finding> {
        let (lurk, input) = (self.lurk, self.watch.input);
        let me = lurk.player;
        let moments = || lurk.story.moments.iter().filter(|m| m.t >= lurk.from);
        let kills: Vec<_> = moments()
            .filter(|m| m.kind == Kind::Kill && m.player == Some(me))
            .filter(|m| (lurk.from + SETTLED_MS..=lurk.to + AFTER_MS).contains(&m.t))
            .collect();
        let died = |m: &&Moment| m.is_death() && m.victim == Some(me) && m.t <= lurk.to;
        let death = moments().find(died).and_then(|death| {
            // A fall or the spike says nothing about the lurk.
            let killer = death.player?;
            (team(input, killer) != team(input, me)).then_some((death, killer))
        });
        // Time alone counts from before the walk back to the team got long enough for a lurk.
        let away = alone_since(input, lurk.story, me, lurk.from);
        let (from, to) = (away + SETTLED_MS, lurk.to + AFTER_MS);
        let mut impact = impact(input, lurk.story, me, from, to);
        let mut found = match death {
            // After a kill the lurk has done its job, and the shots gave it away.
            _ if !kills.is_empty() => self.worked(&kills)?,
            Some((death, killer)) => {
                // Waiting for the player and killing them kept nobody busy.
                impact
                    .pulled
                    .retain(|p| p.enemy != killer || death.t - p.t >= NOISE_MS);
                let mut found = self.lost(death, killer);
                if let Some(first) = impact.pulled.first() {
                    let who = match impact.pulled.len() {
                        1 => self.name(first.enemy),
                        count => format!("{count} enemies"),
                    };
                    let text = format!("kept {who} away from your team's fight first.");
                    found.reasons.push(self.mine(text));
                }
                found
            }
            None if moments().any(|m| died(&m)) => return None,
            None => self.quiet(&impact),
        };
        found.numbers.extend([
            ("impact", f64::from(u8::from(impact.any()))),
            ("damage_dealt", impact.damage),
            ("enemies_pulled", impact.pulled.len() as f64),
            ("team_joined", f64::from(u8::from(self.joined()))),
        ]);
        Some(found)
    }
}

/// One finding for every lurk, with the team's hit it was played around.
pub fn findings<'a>(
    watch: &mut Watch,
    lurks: &[Lurk<'a>],
    fights: &[Fight<'a>],
    plays: &[Play],
) -> Vec<Finding> {
    let told = |lurk: &Lurk<'a>| {
        let mut found = Told {
            watch,
            lurk,
            fights,
        }
        .finding()?;
        let play = plays.iter().find(|p| p.round == lurk.story.number);
        let hit = play.and_then(|p| p.hit_during(lurk.from, lurk.to + NOISE_MS));
        // Only an attacker's lurk is part of the attackers' hit.
        let attacks = side(watch, lurk.story, lurk.player) == Some("attack");
        if let Some(hit) = hit.filter(|_| attacks) {
            found.numbers.push(("team_hit_ms", hit.from as f64));
            found.numbers.push(("team_fight_ms", hit.fight_ms as f64));
        }
        Some(found)
    };
    lurks.iter().filter_map(told).collect()
}
