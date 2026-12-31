//! What the attackers did in a round, worked out from the whole round: where they went, which site
//! they hit and how, whether they were forced off, faked or pulled out, and who played what part.
//!
//! A replay shows where players went and what it cost them. It doesn't show what they meant to do,
//! so a fake is never called clear. The rules are in `docs/plays.md`.

use crate::{
    ground::units,
    guides::{self, Way},
    habits::{self, alive_before, ALONE_M},
    insights::Inputs,
    lurk::{self, Lurk},
    lurks,
    model::{list, nearest, pid, text, Id, Point},
    play::{Outcome, Phase, Play, Role, Sure, AFTER_MS, BEFORE_MS, EXECUTE_PLAYERS},
    story::{parse_pid, team, Kind, Story},
    watch::Watch,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// How often positions are read. A multiple of the 125 ms every upload keeps.
const STEP_MS: i64 = 1000;
/// The finest grid that every upload has positions on.
const READ_MS: i64 = 125;
/// This close to the middle of a site in a straight line is at the site, in metres, unless the walk
/// there is longer than `WALK_M`: then a wall is in between.
const NEAR_M: f64 = 26.0;
const WALK_M: f64 = 45.0;
/// Someone who died this close to a site while the team was hitting it was part of the hit.
const TRIED_M: f64 = 40.0;
/// Players who came to a site haven't left while they are this close.
const CLOSE_M: f64 = 32.0;
/// This close is inside it.
const ON_SITE_M: f64 = 14.0;
/// This close to the middle of mid is holding it.
const MID_M: f64 = 18.0;
/// This close to a way in is in it, and this close to where a side spawned is at spawn.
const AREA_M: f64 = 10.0;
const SPAWN_M: f64 = 20.0;
/// Fewer at a site for up to this long doesn't end a hit.
const PAUSE_MS: i64 = 5000;
/// Coming back to the same site this soon is still the same hit.
const AGAIN_MS: i64 = 10_000;
/// Passing a site for less than this isn't a hit.
const SHORTEST_MS: i64 = 3000;
/// Abilities this long before players arrive belong to the hit.
const PREPARED_MS: i64 = 6000;
/// Abilities this long before and after the first step onto the site are for getting in.
const ENTRY_MS: i64 = 10_000;
const ENTRY_AFTER_MS: i64 = 3000;
/// This many of those make an execute, by at least this many players.
const EXECUTE_UTIL: usize = 2;
/// Getting on site at most this much later than running straight there, with fewer abilities than
/// this, makes a rush. A fast hit with more is an execute.
const RUSH_MS: f64 = 7000.0;
const RUSH_UTIL: usize = 3;
/// Running with a knife out, in metres a millisecond, and how much longer a walk is than a straight
/// line when the walls aren't known.
const RUN_M: f64 = 0.006_75;
const DETOUR: f64 = 1.3;
/// Groups that arrive this far apart came together.
const TOGETHER_MS: i64 = 10_000;
/// Time on the map before a hit, beyond the run there, that makes it a default first.
const DEFAULT_MS: f64 = 12_000.0;
/// Health and shield lost that turns a team around: two thirds of a player with full shields.
const HEAVY: f64 = 100.0;
/// Damage below this is a scratch, not a fight.
const LIGHT: f64 = 50.0;
/// This close to a site and on a way in, with a wall or a corner still to go, is at its entrance.
const DOOR_M: f64 = 40.0;
/// Half the team there for this long is showing itself.
const SHOW_MS: i64 = 5000;
/// What cost a team this long before it turned around, while it only stood there, isn't why. Those
/// who died this soon after showing themselves were stopped there.
const CAUSE_MS: i64 = 15_000;
/// Defenders who stay for a team that only shows itself.
const HELD: usize = 3;
/// A team has turned around once half of it is this much further away than the closest it got.
const TURN_M: f64 = 8.0;
/// Defenders this close to the middle of a site are facing the hit.
const FACING_M: f64 = 30.0;
/// Hitting the other site this soon after leaving one can make the first a fake.
const FAKE_MS: i64 = 25_000;
/// Going straight from one site to the other takes the run and at most this much longer.
const DIRECT_MS: f64 = 6000.0;
/// Abilities that are more than a peek, and how many a few players need to fake without the group.
const FAKE_UTIL: usize = 2;
const FAKE_SURE: usize = 3;
/// Defenders still at the site a team left when it hits the other one.
const FOOLED: usize = 2;
/// This many of the four signs of a fake make it likely.
const SIGNS: usize = 3;
/// Losing the last players this soon after a hit ends it.
const WIPED_MS: i64 = 8000;
/// Players this close to each other, or linked by others who are, are one group.
const GROUP_M: f64 = 15.0;
/// How far into the round both teams have taken up their positions.
const SETUP_MS: i64 = 10_000;
/// Someone who hasn't gone further than this in this time isn't playing.
const IDLE_M: f64 = 8.0;
const IDLE_MS: i64 = 25_000;
/// Someone who only starts moving after this long wasn't at the keyboard.
const AFK_MS: i64 = 20_000;
/// A hit over sooner than this after it went in left no time to join.
const LATE_MS: i64 = 4000;
/// A player further from the hit than this isn't in it.
const AWAY_M: f64 = 30.0;
/// This much further back than the attackers is behind them.
const BEHIND_M: f64 = 10.0;
/// Defenders at one site that make a stack.
const STACK: usize = 3;
/// A way in is where a player walked over this long before they got to the site.
const WAY_MS: i64 = 4000;

/// What the numbers say about a team that went to a site and left again, up to when it turned
/// around: what happened on the way out didn't make it leave.
struct Left {
    lost: usize,
    killed: usize,
    damage: f64,
    on_site: usize,
    util: usize,
    facing: usize,
    /// Attackers still alive when they turned.
    alive: usize,
    ms: i64,
    /// How soon after leaving they hit the other site, if they did.
    next_ms: Option<i64>,
    /// Whether that was about as soon as running there allows.
    direct: bool,
    /// Whether someone was still there when the others hit the other site.
    stayed: bool,
    /// Abilities used there after the turn, up to the hit on the other site.
    decoys: usize,
    /// Defenders still there at that hit.
    fooled: usize,
}

impl Left {
    /// How many of the signs of a fake there are.
    fn signs(&self) -> usize {
        let signs = [
            self.util >= FAKE_UTIL || self.decoys > 0,
            self.stayed,
            self.fooled >= FOOLED,
            self.direct,
        ];
        signs.into_iter().filter(|&sign| sign).count()
    }

    fn fake(&self) -> bool {
        let quick = self.next_ms.is_some_and(|ms| ms <= FAKE_MS);
        // Waiting there and then giving up isn't one, unless something was left behind.
        let left_behind = self.stayed || self.decoys > 0;
        let short = self.util >= FAKE_UTIL && self.ms <= FAKE_MS;
        quick
            && self.lost == 0
            && self.on_site <= 1
            && self.damage < HEAVY
            && (left_behind || short)
    }
}

/// Forced off, faked or pulled out. Only what a hit cost and what it met decide it, never who won
/// the round.
fn judge(left: &Left) -> (Outcome, Sure) {
    use Outcome::{Fake, ForcedOff, PulledOut};
    if left.lost >= 2 && left.alive <= 1 {
        // The last one can't go on alone, whatever the others took with them.
        (ForcedOff, Sure::Clear)
    } else if left.lost > left.killed {
        let sure = left.lost >= 2 || left.on_site >= 2;
        (ForcedOff, if sure { Sure::Clear } else { Sure::Likely })
    } else if left.fake() {
        let sure = left.signs() >= SIGNS && left.damage < LIGHT;
        (Fake, if sure { Sure::Likely } else { Sure::Unclear })
    } else if left.killed > left.lost {
        // They were winning the fight, so nobody made them leave.
        let sure = left.damage < HEAVY;
        (PulledOut, if sure { Sure::Likely } else { Sure::Unclear })
    } else if left.lost > 0 {
        // An even trade. Whether they had to leave depends on who was still there.
        let met = left.facing >= 2 || left.damage >= 2.0 * HEAVY;
        (if met { ForcedOff } else { PulledOut }, Sure::Unclear)
    } else if left.damage >= HEAVY {
        let sure = left.facing > 0;
        (ForcedOff, if sure { Sure::Likely } else { Sure::Unclear })
    } else if left.util == 0 && left.damage < LIGHT {
        (PulledOut, Sure::Clear)
    } else {
        (PulledOut, Sure::Likely)
    }
}

/// How the attackers went into a site.
struct Entry {
    /// How much later than running straight there they got on site, if they did.
    late_ms: Option<f64>,
    util: usize,
    /// Players through each way in, among those who came together.
    ways: Vec<usize>,
}

fn style(entry: &Entry) -> &'static str {
    let players: usize = entry.ways.iter().sum();
    let most = entry.ways.iter().copied().max().unwrap_or(0);
    let rest = players - most;

    if rest >= 2 {
        "split"
    } else if players >= EXECUTE_PLAYERS
        && entry.util < RUSH_UTIL
        && entry.late_ms.is_some_and(|ms| ms <= RUSH_MS)
    {
        "rush"
    } else if rest == 1 {
        "split"
    } else if players >= EXECUTE_PLAYERS && entry.util >= EXECUTE_UTIL {
        "execute"
    } else {
        "contact"
    }
}

/// One place worth going to: a site or mid.
struct Site {
    name: String,
    at: Point,
    /// How far it is from every place on the map on foot, in metres.
    walk: Option<BTreeMap<usize, f64>>,
}

fn flat(a: Point, b: Point) -> f64 {
    (a.x - b.x).hypot(a.y - b.y) / 100.0
}

/// Metres from a point to a line through others, seen from above.
fn off(p: Point, path: &[(f64, f64)]) -> f64 {
    let leg = |pair: &[(f64, f64)]| {
        let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let length = dx * dx + dy * dy;
        let along = if length == 0.0 {
            0.0
        } else {
            (((p.x - ax) * dx + (p.y - ay) * dy) / length).clamp(0.0, 1.0)
        };
        (p.x - ax - along * dx).hypot(p.y - ay - along * dy) / 100.0
    };
    path.windows(2).map(leg).fold(f64::INFINITY, f64::min)
}

fn middle(points: &[(f64, f64)]) -> Option<Point> {
    Some(Point {
        x: habits::median(points.iter().map(|p| p.0).collect())?,
        y: habits::median(points.iter().map(|p| p.1).collect())?,
        z: 0.0,
    })
}

fn plural(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// "A Main", or "A Main and A Link".
fn listed(names: &[String]) -> String {
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// A cast during the round: when, who, and where they were.
struct Cast {
    t: i64,
    by: Id,
    at: Option<Point>,
}

/// The map and the match, for reading one round after another.
struct Reader<'a> {
    input: &'a Inputs<'a>,
    watch: Option<&'a Watch<'a>>,
    ways: &'static [Way],
    sites: Vec<Site>,
    /// Where each side spawns.
    spawns: Vec<(&'static str, Point)>,
    casts: Vec<Cast>,
    lurks: Vec<Lurk<'a>>,
    /// Site, time and planter of every plant, by round.
    plants: BTreeMap<i64, (Option<String>, i64)>,
}

/// One round being read.
struct Round<'a, 'b> {
    all: &'b Reader<'a>,
    story: &'a Story,
    attack: &'a str,
    /// Players who stood where they started.
    idle: BTreeSet<Id>,
    /// When everyone else first went anywhere.
    moved: BTreeMap<Id, i64>,
    /// The plant, or the end of the round.
    until: i64,
    plant: Option<(Option<String>, i64)>,
}

impl<'a> Reader<'a> {
    fn new(
        input: &'a Inputs<'a>,
        watch: Option<&'a Watch<'a>>,
        stories: &'a [Story],
        insights: &Value,
    ) -> Option<Self> {
        let ways = guides::ways(text(&input.parsed.manifest["map"])?);
        let spot = |v: &Value| Some((v["x"].as_f64()?, v["y"].as_f64()?));
        let spikes = list(&insights["spikes"]);
        let names: BTreeSet<&str> = ways.iter().map(|w| w.site.as_str()).collect();
        let sites: Vec<_> = names
            .into_iter()
            .filter_map(|name| {
                let here = spikes.iter().filter(|s| s["site"] == name);
                let mut points: Vec<_> = here.filter_map(|s| spot(&s["at"])).collect();
                if points.is_empty() {
                    let ways = ways.iter().filter(|w| w.site == name);
                    points = ways.filter_map(|w| w.path.last().copied()).collect();
                }
                let at = middle(&points)?;
                let walk = watch.map(|watch| {
                    let places = watch.ground.places.iter().enumerate();
                    let far = places.map(|(i, place)| (flat(place.at, at), i));
                    let mut far: Vec<_> = far.collect();
                    far.sort_by(|a, b| a.0.total_cmp(&b.0));
                    // Every floor there, as a plant's height isn't known.
                    let close = far.first().map_or(0.0, |f| f.0) + 2.0;
                    let from = far.iter().take_while(|f| f.0 <= close).map(|f| f.1);
                    let walk = watch.ground.towards(from);
                    walk.into_iter().map(|(i, far)| (i, far / 100.0)).collect()
                });
                Some(Site {
                    name: name.to_owned(),
                    at,
                    walk,
                })
            })
            .collect();
        if !sites.iter().any(|s| s.name != "Mid") {
            return None;
        }
        let casts = list(&insights["casts"]).iter();
        let casts = casts.filter(|c| c["buy_phase"] != true).filter_map(|c| {
            Some(Cast {
                t: c["t_ms"].as_i64()?,
                by: parse_pid(c["player_id"].as_str()?)?,
                at: spot(&c["at"]).map(|(x, y)| Point { x, y, z: 0.0 }),
            })
        });
        let plants = spikes.iter().filter_map(|s| {
            let site = s["site"].as_str().map(str::to_owned);
            Some((s["round"].as_i64()?, (site, s["planted_ms"].as_i64()?)))
        });
        let spawns = [("Attacker", "attack"), ("Defender", "defense")];
        let spawns = spawns.into_iter().filter_map(|(name, side)| {
            let points = stories.iter().flat_map(|story| {
                let start = input.rounds.iter().find(|r| r.number == story.number);
                let at = start.map_or(story.live, |r| r.start);
                let there = move |id: &Id| {
                    let mine = story.sides.get(team(input, *id));
                    let track = input
                        .tracks
                        .get(id)
                        .filter(|_| mine.is_some_and(|s| s == side))?;
                    // Players are put there a moment after the last round is over.
                    let here = nearest(track, at + STEP_MS)?.position;
                    Some((here.x, here.y))
                };
                story.present.iter().filter_map(there)
            });
            Some((name, middle(&points.collect::<Vec<_>>())?))
        });
        Some(Self {
            input,
            watch,
            ways,
            sites,
            spawns: spawns.collect(),
            casts: casts.collect(),
            lurks: watch.map_or_else(Vec::new, |watch| lurks::detect(watch, stories)),
            plants: plants.collect(),
        })
    }

    fn at(&self, id: Id, t: i64) -> Option<Point> {
        // Every upload has the rows next to these times, so all give the same answer.
        Some(nearest(self.input.tracks.get(&id)?, tick(t))?.position)
    }

    /// Metres to a site in a straight line. `None` when a wall makes the walk much longer.
    fn far(&self, id: Id, t: i64, site: &Site) -> Option<f64> {
        let here = self.at(id, t)?;
        let straight = flat(here, site.at);
        // The walk doesn't know the longest drops, such as the window of Hookah.
        let mut ways = self.ways.iter().filter(|w| w.site == site.name);
        if ways.any(|w| off(here, &w.path) <= AREA_M) {
            return Some(straight);
        }
        let around = site
            .walk
            .as_ref()
            .zip(self.watch)
            .and_then(|(walk, watch)| {
                let place = watch.place(id, tick(t))?;
                Some(walk.get(&place).is_none_or(|&far| far > WALK_M))
            });
        (around != Some(true)).then_some(straight)
    }

    /// The way in a player used: the one they were closest to over the last few seconds.
    fn way(&self, id: Id, t: i64, live: i64, site: &str) -> Option<&'static str> {
        let from = live.max(t - WAY_MS);
        let points: Vec<_> = grid(from, t).filter_map(|t| self.at(id, t)).collect();
        let away = |way: &&Way| points.iter().map(|&p| off(p, &way.path)).sum::<f64>();
        let ways = self.ways.iter().filter(|w| w.site == site);
        ways.min_by(|a, b| away(a).total_cmp(&away(b)))
            .map(|w| w.name.as_str())
    }

    /// What players call the place someone is at.
    fn area(&self, id: Id, t: i64) -> String {
        let Some(here) = self.at(id, t) else {
            return "Unknown".into();
        };
        let site = |limit: f64| {
            let sites = self.sites.iter().filter(|s| s.name != "Mid");
            let sites = sites.filter_map(|s| Some((self.far(id, t, s)?, s)));
            let sites = sites.filter(|(far, _)| *far <= limit);
            let site = sites.min_by(|a, b| a.0.total_cmp(&b.0))?.1;
            Some(format!("{} site", site.name))
        };
        let way = || {
            let ways = self.ways.iter().map(|w| (off(here, &w.path), &w.name));
            let ways = ways.filter(|(far, _)| *far <= AREA_M);
            Some(ways.min_by(|a, b| a.0.total_cmp(&b.0))?.1.clone())
        };
        let spawn = || {
            let spawns = self
                .spawns
                .iter()
                .map(|(name, at)| (flat(here, *at), *name));
            spawns.min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let at_spawn = || {
            let (_, name) = spawn().filter(|(far, _)| *far <= SPAWN_M)?;
            Some(format!("{name} spawn"))
        };
        site(ON_SITE_M)
            .or_else(way)
            .or_else(|| site(NEAR_M))
            .or_else(at_spawn)
            .or_else(|| Some(format!("{} side", spawn()?.1)))
            .unwrap_or_else(|| "Unknown".into())
    }
}

/// The closest time that every upload has positions for.
fn tick(t: i64) -> i64 {
    (t + READ_MS / 2).div_euclid(READ_MS) * READ_MS
}

/// Times from the first to the last, on the grid that every upload keeps.
fn grid(from: i64, to: i64) -> impl DoubleEndedIterator<Item = i64> {
    let first = (from + STEP_MS - 1).div_euclid(STEP_MS);
    (first..=to.div_euclid(STEP_MS)).map(|i| i * STEP_MS)
}

/// Players in one place.
struct Together {
    area: String,
    ids: Vec<Id>,
}

impl<'a> Round<'a, '_> {
    fn attackers(&self, t: i64) -> Vec<Id> {
        self.side(t, true)
    }

    /// Attackers who have left the spot where they started. Someone who isn't back at the keyboard
    /// yet can't be part of what the team does.
    fn moving(&self, t: i64) -> Vec<Id> {
        let mut ids = self.attackers(t);
        ids.retain(|id| self.moved.get(id).is_some_and(|&at| at <= t));
        ids
    }

    fn defenders(&self, t: i64) -> Vec<Id> {
        self.side(t, false)
    }

    fn side(&self, t: i64, attack: bool) -> Vec<Id> {
        let mut ids: Vec<_> = alive_before(self.story, t).into_iter().collect();
        ids.retain(|id| (team(self.all.input, *id) == self.attack) == attack);
        ids.retain(|id| !self.idle.contains(id));
        ids
    }

    fn near(&self, ids: &[Id], t: i64, site: &Site, limit: f64) -> Vec<Id> {
        let close = |&&id: &&Id| self.all.far(id, t, site).is_some_and(|far| far <= limit);
        ids.iter().filter(close).copied().collect()
    }

    /// Players on a way into a site, just outside it or closer.
    fn doors(&self, ids: &[Id], t: i64, site: &Site) -> Vec<Id> {
        let there = |&&id: &&Id| {
            self.all.at(id, t).is_some_and(|p| {
                let mut ways = self.all.ways.iter().filter(|w| w.site == site.name);
                flat(p, site.at) <= DOOR_M && ways.any(|w| off(p, &w.path) <= AREA_M)
            })
        };
        ids.iter().filter(there).copied().collect()
    }

    /// When a player died for good. A revive undoes a death.
    fn death(&self, id: Id) -> Option<i64> {
        let mut died = None;
        for m in self.story.moments.iter().filter(|m| m.victim == Some(id)) {
            if m.is_death() {
                died = died.or(Some(m.t));
            } else if m.kind == Kind::Revive {
                died = None;
            }
        }
        died
    }

    /// Players who died during a stretch and weren't alive again at the end of it.
    fn fell(&self, from: i64, to: i64) -> Vec<(i64, Id, Option<Id>)> {
        let back = alive_before(self.story, to + 1);
        let mut fell: BTreeMap<Id, (i64, Option<Id>)> = BTreeMap::new();
        for m in self.story.moments.iter().filter(|m| m.is_death()) {
            if let Some(id) = m
                .victim
                .filter(|id| (from..=to).contains(&m.t) && !back.contains(id))
            {
                fell.insert(id, (m.t, m.player));
            }
        }
        let mut fell: Vec<_> = fell.into_iter().map(|(id, (t, by))| (t, id, by)).collect();
        fell.sort_unstable_by_key(|f| f.0);
        fell
    }

    /// Those who died and those who were killed around a site: when, for each side.
    fn toll(&self, who: &[Id], site: &Site, from: i64, to: i64) -> (Vec<i64>, Vec<i64>) {
        let (mut lost, mut killed) = (Vec::new(), Vec::new());
        for (t, victim, by) in self.fell(from, to) {
            let close = self
                .all
                .at(victim, t)
                .is_some_and(|p| flat(p, site.at) <= TRIED_M);
            if team(self.all.input, victim) == self.attack {
                if who.contains(&victim) || close {
                    lost.push(t);
                }
            } else if close || by.is_some_and(|by| who.contains(&by)) {
                killed.push(t);
            }
        }
        (lost, killed)
    }

    fn hurt(&self, who: &[Id], from: i64, to: i64) -> f64 {
        let input = self.all.input;
        let hurt = input.damage.iter().filter(|d| {
            (from..=to).contains(&d.t)
                && who.contains(&d.victim)
                && team(input, d.attacker) != self.attack
        });
        hurt.map(|d| d.lost).fold(0.0, |sum, lost| sum + lost)
    }

    /// When those who came turned around: the last time half of the survivors were about as close as
    /// they ever got.
    fn turned(&self, hit: &Phase, site: &Site) -> i64 {
        let mut who = self.attackers(hit.to);
        who.retain(|id| hit.who.contains(id));
        let half = |t: i64| {
            let far = who
                .iter()
                .filter_map(|&id| Some(flat(self.all.at(id, t)?, site.at)));
            Some((t, habits::median(far.collect())?))
        };
        let far: Vec<_> = grid(hit.from, hit.to).filter_map(half).collect();
        let least = far.iter().map(|f| f.1).fold(f64::INFINITY, f64::min);
        let last = far.iter().rfind(|f| f.1 <= least + TURN_M);
        last.map_or(hit.to, |f| f.0)
    }

    /// Whether enough attackers are at a site for a hit.
    fn hitting(&self, t: i64, site: &Site) -> bool {
        let alive = self.moving(t);
        let near = self.near(&alive, t, site, NEAR_M).len();
        let inside = self.near(&alive, t, site, ON_SITE_M).len();
        near >= alive.len().div_ceil(2).max(2) || inside >= alive.len().clamp(1, 2)
    }

    /// Stretches in which something held, with short breaks left in.
    fn stretches(&self, holds: impl Fn(i64) -> bool) -> Vec<(i64, i64)> {
        let mut found: Vec<(i64, i64)> = Vec::new();
        for t in grid(self.story.live, self.until).filter(|&t| holds(t)) {
            match found.last_mut() {
                Some((_, last)) if t - *last <= PAUSE_MS => *last = t,
                _ => found.push((t, t)),
            }
        }
        found
    }

    fn hits(&self) -> Vec<Phase> {
        let mut spans: Vec<(i64, i64, &Site)> = Vec::new();
        for site in self.all.sites.iter().filter(|s| s.name != "Mid") {
            let found = self.stretches(|t| self.hitting(t, site));
            spans.extend(found.into_iter().map(|(from, to)| (from, to, site)));
        }
        spans.retain(|(from, to, _)| to - from >= SHORTEST_MS || self.until - to < STEP_MS);
        if let Some((Some(name), t)) = &self.plant {
            // However few were there, a plant is a hit.
            let site = self.all.sites.iter().find(|s| s.name == *name);
            let covered = |s: &(i64, i64, &Site)| s.2.name == *name && s.1 >= t - PAUSE_MS;
            if let Some(site) = site.filter(|_| !spans.iter().any(covered)) {
                let alive = self.attackers(*t);
                let here = |at: &i64| !self.near(&alive, *at, site, NEAR_M).is_empty();
                let from = grid(self.story.live, *t).rev().take_while(here).last();
                spans.push((from.unwrap_or(*t), *t, site));
            }
        }
        spans.sort_by_key(|s| s.0);
        let mut merged: Vec<(i64, i64, &Site)> = Vec::new();
        for span in spans {
            match merged.last_mut() {
                Some(last) if last.2.name == span.2.name && span.0 - last.1 <= AGAIN_MS => {
                    last.1 = last.1.max(span.1);
                }
                _ => merged.push(span),
            }
        }
        // Those who came are still in the fight for it while most of them stay close.
        let starts: Vec<_> = merged.iter().map(|s| s.0).collect();
        for (i, (from, to, site)) in merged.iter_mut().enumerate() {
            let came: BTreeSet<_> = grid(*from, *to)
                .flat_map(|t| self.near(&self.attackers(t), t, site, NEAR_M))
                .collect();
            let limit = starts.get(i + 1).map_or(self.until, |next| next - STEP_MS);
            let stay = |t: &i64| {
                let alive = self.attackers(*t);
                let left: Vec<_> = came.iter().filter(|id| alive.contains(id)).collect();
                let close = |id: &&&Id| {
                    self.all
                        .at(***id, *t)
                        .is_some_and(|p| flat(p, site.at) <= CLOSE_M)
                };
                left.iter().filter(close).count() * 2 > left.len()
            };
            if let Some(t) = grid(*to + 1, limit).take_while(stay).last() {
                *to = t;
            }
        }
        // Now that they last longer, some run into each other.
        merged.dedup_by(|next, last| {
            let same = last.2.name == next.2.name && next.0 - last.1 <= AGAIN_MS;
            if same {
                last.1 = last.1.max(next.1);
            }
            same
        });
        // Two sites at once: the one with the plant, or more players, is the hit.
        let mut hits: Vec<_> = merged
            .into_iter()
            .map(|(from, to, site)| self.hit(from, to, site, "hit"))
            .collect();
        let planted = |p: &Phase| {
            let plant = self.plant.as_ref().and_then(|(site, _)| site.as_deref());
            plant == Some(p.site()) && p.to >= self.until - PAUSE_MS
        };
        let weights: Vec<_> = hits
            .iter()
            .map(|p| (planted(p), p.who.len(), p.from, p.to))
            .collect();
        let mut i = 0;
        hits.retain(|_| {
            let mine = weights[i];
            i += 1;
            !weights
                .iter()
                .any(|w| (w.0, w.1) > (mine.0, mine.1) && w.2 <= mine.2 && w.3 >= mine.3)
        });
        self.shows(&mut hits);
        hits
    }

    /// Add the times the team showed itself at a site's entrance without going in, when it went for
    /// another site afterwards or died there. Standing there quietly is a default.
    fn shows(&self, hits: &mut Vec<Phase>) {
        let mut found: Vec<Phase> = Vec::new();
        for site in self.all.sites.iter().filter(|s| s.name != "Mid") {
            let spans = self.stretches(|t| {
                let alive = self.attackers(t);
                self.doors(&alive, t, site).len() >= alive.len().div_ceil(2).max(2)
            });
            for (from, to) in spans {
                // The way to a hit, or back from it, is part of it.
                let close = |h: &Phase| {
                    h.site() == site.name && h.from - AGAIN_MS <= to && h.to + AGAIN_MS >= from
                };
                // With another hit going on, these are the rest of the team.
                let beside = |h: &Phase| 2 * (h.to.min(to) - h.from.max(from)) > to - from;
                // Less will do where the round ended.
                let ended = self.until - to < 2 * STEP_MS && to - from >= SHORTEST_MS;
                if to - from < SHOW_MS && !ended || hits.iter().any(|h| close(h) || beside(h)) {
                    continue;
                }
                let show = self.hit(from, to, site, "show");
                let facing = self.facing(site, to);
                let fight = show.lost + show.killed > 0 || show.damage >= LIGHT;
                let pressure = show.util >= FAKE_UTIL || show.util > 0 && facing >= FOOLED;
                if fight || pressure || facing >= HELD {
                    found.push(show);
                }
            }
        }
        found.sort_by_key(|p| p.from);
        let all: Vec<_> = hits
            .iter()
            .chain(&found)
            .map(|p| (p.from, p.site.clone()))
            .collect();
        found.retain(|p| {
            let next = all
                .iter()
                .filter(|(from, _)| *from > p.from)
                .min_by_key(|n| n.0);
            // Nothing came after it: only where the round was lost.
            next.map_or(self.over(p), |(_, site)| *site != p.site)
        });
        hits.append(&mut found);
        hits.sort_by_key(|p| p.from);
    }

    /// Whether everyone who showed up died there or soon after.
    fn over(&self, show: &Phase) -> bool {
        let fell = |&id: &Id| self.death(id).is_some_and(|t| t <= show.to + CAUSE_MS);
        self.plant.is_none() && show.who.iter().all(fell)
    }

    /// The most defenders around a site in the last seconds before a moment.
    fn facing(&self, site: &Site, t: i64) -> usize {
        let there = |t| self.near(&self.defenders(t), t, site, FACING_M).len();
        grid(t - PAUSE_MS, t).map(there).max().unwrap_or(0)
    }

    /// Everything that can be counted about a hit.
    fn hit(&self, from: i64, to: i64, site: &Site, kind: &'static str) -> Phase {
        let (all, input) = (self.all, self.all.input);
        let mut phase = Phase::new(kind, Some(site.name.clone()), from, to);
        let mut arrived: BTreeMap<Id, i64> = BTreeMap::new();
        let mut inside: BTreeMap<Id, i64> = BTreeMap::new();
        for t in grid(from, to).chain((to % STEP_MS != 0).then_some(to)) {
            let alive = self.attackers(t);
            let there = match kind {
                "show" => self.doors(&alive, t, site),
                _ => self.near(&alive, t, site, NEAR_M),
            };
            for id in there {
                arrived.entry(id).or_insert(t);
            }
            let on = self.near(&alive, t, site, ON_SITE_M);
            phase.on_site = phase.on_site.max(on.len());
            for id in on {
                inside.entry(id).or_insert(t);
            }
        }
        // Those who died on the way in were part of it too.
        for m in self.story.moments.iter().filter(|m| m.is_death()) {
            let Some(id) = m.victim.filter(|&id| team(input, id) == self.attack) else {
                continue;
            };
            let close = |p: Point| {
                let mut ways = all.ways.iter().filter(|w| w.site == site.name);
                flat(p, site.at) <= TRIED_M && ways.any(|w| off(p, &w.path) <= AREA_M)
            };
            let during = (from - BEFORE_MS..=to).contains(&m.t);
            if during && !self.idle.contains(&id) && all.at(id, m.t).is_some_and(close) {
                arrived.entry(id).or_insert(m.t);
            }
        }
        phase.who = arrived.keys().copied().collect();
        // The second one on site: one player looking isn't the hit.
        let mut steps: Vec<_> = inside.values().copied().collect();
        steps.sort_unstable();
        let first = steps.get(1).or(steps.first()).copied();
        let mut arrivals: Vec<_> = arrived.values().copied().collect();
        arrivals.sort_unstable();
        phase.go = first.unwrap_or_else(|| arrivals.get(arrivals.len() / 2).map_or(from, |&t| t));
        let mut ways: BTreeMap<&str, Vec<Id>> = BTreeMap::new();
        for (&id, &t) in &arrived {
            if let Some(way) = all.way(id, t, self.story.live, &site.name) {
                ways.entry(way).or_default().push(id);
            }
        }
        // Those who weren't there when it went in came later.
        let with = |id: &&Id| arrived[*id] <= phase.go + TOGETHER_MS / 2;
        let together: Vec<_> = ways
            .values()
            .map(|ids| ids.iter().filter(with).count())
            .filter(|&count| count > 0)
            .collect();
        let mut ways: Vec<_> = ways
            .into_iter()
            .map(|(n, ids)| (n.to_owned(), ids))
            .collect();
        ways.sort_by_key(|(_, ids)| std::cmp::Reverse(ids.len()));
        phase.ways = ways;

        let (start, end) = (from - BEFORE_MS, to + AFTER_MS);
        let (lost, killed) = self.toll(&phase.who, site, start, end);
        let first_death = lost.iter().chain(&killed).min().copied();
        phase.set = first_death.map_or(phase.go, |t| phase.go.min(t.max(from)));
        phase.fight_ms = first_death.map_or(0, |t| (to - t).max(0));
        (phase.lost, phase.killed) = (lost.len(), killed.len());
        phase.damage = self.hurt(&phase.who, start, end);
        let mine = |id: Id| team(input, id) == self.attack;
        let util = |from: i64, to: i64| {
            let casts = all
                .casts
                .iter()
                .filter(|c| (from..=to).contains(&c.t) && mine(c.by));
            let here = casts.filter(|c| {
                phase.who.contains(&c.by) || c.at.is_some_and(|at| flat(at, site.at) <= NEAR_M)
            });
            here.count()
        };
        phase.util = util(from - PREPARED_MS, to + STEP_MS);
        let run = self.run_ms(site);
        phase.style = style(&Entry {
            late_ms: first.map(|t| (t - self.story.live) as f64 - run),
            util: util(phase.go - ENTRY_MS, phase.go + ENTRY_AFTER_MS),
            ways: together,
        });
        phase
    }

    /// How long running straight to a site takes.
    fn run_ms(&self, site: &Site) -> f64 {
        let walk = self
            .all
            .watch
            .zip(site.walk.as_ref())
            .and_then(|(watch, walk)| {
                let starts = self.attackers(self.story.live).into_iter();
                let far = starts
                    .filter_map(|id| walk.get(&watch.place(id, tick(self.story.live))?).copied());
                habits::median(far.collect())
            });
        let far = walk.or_else(|| {
            let starts = self.attackers(self.story.live).into_iter();
            let far =
                starts.filter_map(|id| Some(flat(self.all.at(id, self.story.live)?, site.at)));
            Some(DETOUR * habits::median(far.collect())?)
        });
        (far.unwrap_or(0.0) - ON_SITE_M).max(0.0) / RUN_M
    }

    /// How each hit ended, the last one first: a fake needs a hit after it.
    fn ends(&self, hits: &mut [Phase]) {
        for i in 0..hits.len() {
            let next = hits.get(i + 1).map(|p| (p.from, p.site.clone()));
            let last = next.is_none();
            let hit = &hits[i];
            let site = self
                .all
                .sites
                .iter()
                .find(|s| s.name == hit.site())
                .unwrap();
            let after = self.attackers(hit.to + AFTER_MS);
            let survivors = hit.who.iter().filter(|id| after.contains(id)).count();
            let planted = self.plant.as_ref().is_some_and(|(name, t)| {
                name.as_deref() == Some(hit.site()) && t - hit.to <= PAUSE_MS
            });
            let won = self.story.winner.as_deref() == Some(self.attack);
            let ended = self.plant.is_none() && self.until - hit.to <= WIPED_MS && last;
            let gone = last
                && (self.attackers(hit.to + WIPED_MS).is_empty()
                    || hit.kind == "show" && self.over(hit));
            let (outcome, sure) = if planted && last {
                (Outcome::Planted, Sure::Clear)
            } else if ended && won {
                (Outcome::Won, Sure::Clear)
            } else if gone || survivors == 0 || after.is_empty() {
                (Outcome::Wiped, Sure::Clear)
            } else if ended {
                (Outcome::Time, Sure::Clear)
            } else {
                let turn = self.turned(hit, site);
                let start = match hit.kind {
                    "show" => (hit.from - BEFORE_MS).max(turn - CAUSE_MS),
                    _ => hit.from - BEFORE_MS,
                };
                let (lost, killed) = self.toll(&hit.who, site, start, turn);
                let other = next.filter(|(_, name)| *name != hit.site);
                let then = other.as_ref().map(|(from, _)| *from);
                let left = Left {
                    lost: lost.len(),
                    killed: killed.len(),
                    damage: self.hurt(&hit.who, start, turn),
                    on_site: hit.on_site,
                    util: self.casts_at(site, hit.from - PREPARED_MS, turn),
                    facing: self.facing(site, turn),
                    alive: self.attackers(turn).len(),
                    ms: turn - hit.from,
                    next_ms: then.map(|from| from - turn),
                    direct: other.as_ref().is_some_and(|(from, name)| {
                        let mut sites = self.all.sites.iter();
                        let there = sites.find(|s| Some(&s.name) == name.as_ref());
                        let run = there.map_or(0.0, |s| flat(site.at, s.at) * DETOUR / RUN_M);
                        (from - turn) as f64 <= run + DIRECT_MS
                    }),
                    stayed: then
                        .is_some_and(|t| !self.doors(&self.attackers(t), t, site).is_empty()),
                    decoys: then.map_or(0, |t| self.casts_at(site, hit.to + STEP_MS, t + PAUSE_MS)),
                    fooled: then.map_or(0, |t| {
                        self.near(&self.defenders(t), t, site, FACING_M).len()
                    }),
                };
                let judged = judge(&left);
                let mut reasons = reasons(hit, &left, other.and_then(|(_, name)| name).as_deref());
                let late = hit.lost.saturating_sub(left.lost);
                if late > 0 {
                    reasons.push(format!("Lost {late} on the way out"));
                }
                hits[i].reasons = reasons;
                (hits[i].lost, hits[i].killed) = (left.lost, left.killed);
                hits[i].damage = left.damage;
                judged
            };
            hits[i].outcome = Some(outcome);
            hits[i].sure = sure;
        }
    }

    /// Abilities the attackers used around a site during a stretch.
    fn casts_at(&self, site: &Site, from: i64, to: i64) -> usize {
        let casts = self.all.casts.iter().filter(|c| {
            (from..=to).contains(&c.t)
                && team(self.all.input, c.by) == self.attack
                && c.at.is_some_and(|at| flat(at, site.at) <= DOOR_M)
        });
        casts.count()
    }

    /// Abilities used at one site by a few while the group went to the other.
    fn fakes(&self, hits: &[Phase]) -> Vec<Phase> {
        let Some(main) = hits.last().filter(|h| h.who.len() > 1) else {
            return Vec::new();
        };
        let window = main.go - FAKE_MS..=main.go + ENTRY_AFTER_MS;
        let mut found = Vec::new();
        for site in self.all.sites.iter().filter(|s| s.name != "Mid") {
            let taken = |p: &Phase| {
                // Those who stay after a fake are part of it.
                let end = if p.outcome == Some(Outcome::Fake) {
                    p.to + FAKE_MS
                } else {
                    p.to
                };
                p.site() == site.name && end >= *window.start() && p.from <= *window.end()
            };
            if site.name == main.site() || hits.iter().any(taken) {
                continue;
            }
            let casts: Vec<_> = self
                .all
                .casts
                .iter()
                .filter(|c| window.contains(&c.t) && team(self.all.input, c.by) == self.attack)
                .filter(|c| c.at.is_some_and(|at| flat(at, site.at) <= FACING_M))
                .collect();
            let who: BTreeSet<_> = casts.iter().map(|c| c.by).collect();
            let (Some(first), Some(last)) = (casts.first(), casts.last()) else {
                continue;
            };
            // Someone who died there was fighting for it.
            let died = |&id: &Id| self.death(id).is_some_and(|t| t <= last.t + AFTER_MS);
            // Two abilities from one player are too little to go on.
            let needed = if who.len() == 1 { FAKE_SURE } else { FAKE_UTIL };
            if casts.len() < needed || who.len() >= main.who.len() || who.iter().any(died) {
                continue;
            }
            let mut phase = Phase::new("hit", Some(site.name.clone()), first.t, last.t);
            phase.who = who.into_iter().collect();
            for &id in &phase.who {
                if let Some(way) = self.all.way(id, first.t, self.story.live, &site.name) {
                    match phase.ways.iter_mut().find(|(name, _)| name == way) {
                        Some((_, ids)) => ids.push(id),
                        None => phase.ways.push((way.to_owned(), vec![id])),
                    }
                }
            }
            phase.util = casts.len();
            phase.outcome = Some(Outcome::Fake);
            phase.sure = if casts.len() >= FAKE_SURE {
                Sure::Likely
            } else {
                Sure::Unclear
            };
            phase.reasons = vec![
                format!(
                    "{} there",
                    plural(casts.len(), "ability").replace("abilitys", "abilities")
                ),
                format!("{} went {} instead", main.who.len(), main.site()),
            ];
            found.push(phase);
        }
        found
    }

    /// Holding mid between hits.
    fn mid(&self, hits: &[Phase]) -> Vec<Phase> {
        let Some(site) = self.all.sites.iter().find(|s| s.name == "Mid") else {
            return Vec::new();
        };
        let busy = |t: i64| hits.iter().any(|h| (h.from..=h.to).contains(&t));
        let held = self.stretches(|t| {
            let alive = self.attackers(t);
            let near = self.near(&alive, t, site, MID_M).len();
            !busy(t) && near >= alive.len().div_ceil(2).max(2)
        });
        let long = held.into_iter().filter(|(from, to)| to - from >= PAUSE_MS);
        let mut phases: Vec<_> = long
            .map(|(from, to)| {
                let mut phase = self.hit(from, to, site, "mid");
                phase.style = "none";
                phase
            })
            .collect();
        phases.retain(|p| !hits.iter().any(|h| h.from <= p.from && h.to >= p.to));
        phases
    }

    fn defaults(&self, phases: &[Phase]) -> Option<Phase> {
        let first = phases.iter().min_by_key(|p| p.from);
        let until = first.map_or(self.until, |p| p.from);
        let run = first
            .and_then(|p| {
                self.all
                    .sites
                    .iter()
                    .find(|s| Some(&s.name) == p.site.as_ref())
            })
            .map_or(0.0, |site| self.run_ms(site));
        let spent = (until - self.story.live) as f64 - run;
        (spent >= DEFAULT_MS).then(|| {
            let mut phase = Phase::new("default", None, self.story.live, until);
            let within = |t: i64| (phase.from..phase.to - BEFORE_MS).contains(&t);
            let mine = |id: Id| team(self.all.input, id) == self.attack;
            let deaths = self
                .story
                .moments
                .iter()
                .filter(|m| m.is_death() && within(m.t));
            let victims: Vec<_> = deaths.filter_map(|m| m.victim).collect();
            let casts = self.all.casts.iter().filter(|c| within(c.t) && mine(c.by));
            let util = casts.count();
            phase.lost = victims.iter().filter(|&&id| mine(id)).count();
            phase.killed = victims.len() - phase.lost;
            phase.util = util;
            phase
        })
    }

    /// Players by where they are together, the largest group first.
    fn groups(&self, ids: &[Id], t: i64) -> Vec<Together> {
        let mut left = ids.to_vec();
        let mut found: Vec<Together> = Vec::new();
        while let Some(first) = left.pop() {
            let mut ids = vec![first];
            let mut next = 0;
            while next < ids.len() {
                let here = self.all.at(ids[next], t);
                let near = |id: &Id| {
                    let there = self.all.at(*id, t);
                    here.zip(there)
                        .is_some_and(|(a, b)| units(a, b) <= GROUP_M * 100.0)
                };
                let (close, far) = left.into_iter().partition(near);
                ids.extend::<Vec<_>>(close);
                left = far;
                next += 1;
            }
            let mut names: BTreeMap<String, usize> = BTreeMap::new();
            for &id in &ids {
                *names.entry(self.all.area(id, t)).or_default() += 1;
            }
            let area = names.into_iter().max_by_key(|(_, count)| *count).unwrap().0;
            match found.iter_mut().find(|g| g.area == area) {
                Some(group) => group.ids.extend(ids),
                None => found.push(Together { area, ids }),
            }
        }
        for group in &mut found {
            group.ids.sort_unstable();
        }
        found.sort_by_key(|g| (std::cmp::Reverse(g.ids.len()), g.area.clone()));
        found
    }

    /// Where everyone is. At a hit, those in it are together by the way they came in.
    fn position(&self, t: i64, label: String, hit: Option<&Phase>) -> Value {
        let doc = |groups: &[Together]| -> Vec<Value> {
            let ids = |g: &Together| g.ids.iter().map(|&id| pid(id)).collect::<Vec<_>>();
            groups
                .iter()
                .map(|g| json!({"area": g.area, "player_ids": ids(g)}))
                .collect()
        };
        let mut left = self.attackers(t);
        let mut attack = Vec::new();
        if let Some(hit) = hit {
            let site = self.all.sites.iter().find(|s| s.name == hit.site());
            let close = |id: &Id| {
                let far = self.all.at(*id, t).zip(site).map(|(p, s)| flat(p, s.at));
                far.is_some_and(|far| far <= DOOR_M)
            };
            for (way, who) in &hit.ways {
                let here = |id: &Id| left.contains(id) && close(id);
                let ids: Vec<_> = who.iter().copied().filter(here).collect();
                left.retain(|id| !ids.contains(id));
                if !ids.is_empty() {
                    attack.push(Together {
                        area: way.clone(),
                        ids,
                    });
                }
            }
        }
        attack.extend(self.groups(&left, t));
        attack.sort_by_key(|g| std::cmp::Reverse(g.ids.len()));
        let defense = self.groups(&self.defenders(t), t);
        let split: Vec<_> = attack.iter().map(|g| g.ids.len().to_string()).collect();
        json!({"t_ms": t, "label": label, "split": split.join("-"),
            "attack": doc(&attack), "defense": doc(&defense)})
    }

    /// The part every attacker played in a hit.
    fn roles(&self, hit: &Phase, fakes: &[Id]) -> BTreeMap<Id, Role> {
        let input = self.all.input;
        let site = self
            .all
            .sites
            .iter()
            .find(|s| s.name == hit.site())
            .unwrap();
        let t = hit.go;
        let main = hit
            .ways
            .first()
            .map(|(_, ids)| ids.as_slice())
            .unwrap_or_default();
        // The first on site leads, or the first to die trying.
        let inside = grid(hit.from, hit.to).find_map(|t| {
            let on = self.near(&hit.who, t, site, ON_SITE_M);
            let alive = self.attackers(t);
            let far = |id: &Id| self.all.far(*id, t, site).unwrap_or(f64::INFINITY);
            let on = on.into_iter().filter(|id| alive.contains(id));
            on.min_by(|a, b| far(a).total_cmp(&far(b)))
                .map(|id| (t, id))
        });
        let mut deaths = self
            .story
            .moments
            .iter()
            .filter(|m| m.is_death() && hit.covers(m.t));
        let fell = deaths.find_map(|m| Some((m.t, m.victim.filter(|id| hit.who.contains(id))?)));
        let entry = inside.into_iter().chain(fell).min().map(|(_, id)| id);
        let mut roles = BTreeMap::new();
        let team = self
            .story
            .present
            .iter()
            .copied()
            .filter(|&id| team(input, id) == self.attack && !self.idle.contains(&id));
        for id in team {
            let gone = self.death(id).is_some_and(|died| died < t);
            let role = if hit.who.contains(&id) {
                if entry == Some(id) && hit.who.len() > 1 {
                    Role::Entry
                } else if main.contains(&id) {
                    Role::Group
                } else {
                    Role::Split
                }
            } else if gone {
                Role::Out
            } else if fakes.contains(&id) {
                Role::Fake
            } else {
                self.away(id, hit)
            };
            // Someone who was still at spawn when the others left has no part in this.
            let start = self.story.live + AFK_MS;
            let afk = self.moved.get(&id).is_none_or(|&at| at > start);
            if !(afk && matches!(role, Role::Lurk | Role::Late)) {
                roles.insert(id, role);
            }
        }
        roles
    }

    /// The part of someone who wasn't at the hit. Late takes everything: alone, far away, no lurk
    /// and nothing to show for it.
    fn away(&self, id: Id, hit: &Phase) -> Role {
        let input = self.all.input;
        let lurked = self.all.lurks.iter().any(|l| {
            l.player == id
                && l.story.number == self.story.number
                && l.from <= hit.to
                && l.to >= hit.from - PAUSE_MS
        });
        let mates = hit
            .who
            .iter()
            .filter_map(|&mate| habits::apart(input, id, mate, hit.go));
        let far = mates.fold(f64::INFINITY, f64::min);
        // Further back on the same way in is still with them.
        let behind = || {
            let area = self.all.area(id, hit.go);
            far <= AWAY_M && hit.ways.iter().any(|(name, _)| *name == area)
        };
        if !lurked && (far <= GROUP_M || behind()) {
            return Role::Group;
        }
        let near = habits::nearest_teammate(input, self.story, id, hit.go);
        let alone = near.is_none_or(|away| away > ALONE_M);
        // Without walls nobody can tell a lurk from being late.
        let quick = hit.to - hit.go < LATE_MS;
        if lurked || !alone || far <= AWAY_M || quick || self.all.watch.is_none() {
            return Role::Lurk;
        }
        let since = habits::alone_since(input, self.story, id, hit.go);
        let until = (hit.to + PAUSE_MS).min(self.story.end);
        let impact = lurk::impact(input, self.story, id, since, until);
        let idle = impact.kills == 0 && impact.damage == 0.0 && impact.pulled.is_empty();
        if idle {
            Role::Late
        } else {
            Role::Lurk
        }
    }

    /// Parts in a round without a hit, from where everyone was.
    fn spread(&self, t: i64) -> BTreeMap<Id, Role> {
        let mut roles = BTreeMap::new();
        for id in self.attackers(self.story.live) {
            roles.insert(id, Role::Out);
        }
        for (i, group) in self.groups(&self.attackers(t), t).iter().enumerate() {
            for &id in &group.ids {
                let role = match (i, group.ids.len()) {
                    (0, _) => Role::Group,
                    (_, 1) => Role::Lurk,
                    _ => Role::Split,
                };
                roles.insert(id, role);
            }
        }
        roles
    }

    fn role_docs(
        &self,
        roles: &BTreeMap<Id, Role>,
        t: i64,
        until: i64,
        hit: Option<&Phase>,
    ) -> Vec<Value> {
        let docs = roles.iter().map(|(&id, &role)| {
            let died = self.death(id);
            let when = died.filter(|&died| died < t).unwrap_or(t);
            let way = hit.and_then(|h| h.ways.iter().find(|(_, ids)| ids.contains(&id)));
            let area = way.map_or_else(|| self.all.area(id, when), |(name, _)| name.clone());
            let with = self.attackers(when).into_iter().filter(|&other| {
                other != id
                    && habits::apart(self.all.input, id, other, when).is_some_and(|d| d <= ALONE_M)
            });
            json!({"player_id": pid(id), "role": role.name(), "area": area,
                "with": with.map(pid).collect::<Vec<_>>(),
                "until_ms": died.unwrap_or(until).min(until)})
        });
        docs.collect()
    }

    /// The site a defender is playing: the closest one on foot.
    fn holds(&self, id: Id, t: i64) -> Option<&str> {
        let here = self.all.at(id, t)?;
        // With three sites nobody is said to play mid.
        let three = self.all.sites.iter().filter(|s| s.name != "Mid").count() > 2;
        let sites = self.all.sites.iter().filter(|s| !three || s.name != "Mid");
        let far = |site: &Site| {
            let place = self.all.watch.and_then(|w| w.place(id, tick(t)));
            let walk = site
                .walk
                .as_ref()
                .zip(place)
                .and_then(|(walk, p)| walk.get(&p).copied());
            walk.unwrap_or_else(|| flat(here, site.at) * DETOUR)
        };
        let site = sites.min_by(|a, b| far(a).total_cmp(&far(b)))?;
        Some(&site.name)
    }

    fn defense(&self, hit: Option<&Phase>, setup: i64) -> Value {
        let holders = self.defenders(setup);
        let start: BTreeMap<Id, &str> = holders
            .iter()
            .filter_map(|&id| Some((id, self.holds(id, setup)?)))
            .collect();
        let count = |site: &str| start.values().filter(|s| **s == site).count();
        let mut names: Vec<&str> = self.all.sites.iter().map(|s| s.name.as_str()).collect();
        names.sort_by_key(|name| match *name {
            "A" => 0,
            "Mid" => 1,
            _ => 2,
        });
        let three = names.len() > 3 || names.contains(&"C");
        names.retain(|name| !three || *name != "Mid");
        let split: Vec<_> = names.iter().map(|name| count(name).to_string()).collect();

        let end = hit.map_or(self.until, |h| h.to);
        let mut rotated = Vec::new();
        let mut moved = BTreeSet::new();
        for (&id, &from) in &start {
            let target = hit.map(|h| h.site());
            let site = self
                .all
                .sites
                .iter()
                .find(|s| Some(s.name.as_str()) == target);
            let Some(site) = site.filter(|s| s.name != from) else {
                continue;
            };
            let came = grid(setup, end).find(|&t| {
                self.defenders(t).contains(&id) && !self.near(&[id], t, site, NEAR_M).is_empty()
            });
            if let Some(t) = came {
                moved.insert(id);
                rotated
                    .push(json!({"player_id": pid(id), "from": from, "to": site.name, "t_ms": t}));
            }
        }
        let roles: Vec<_> = start
            .iter()
            .map(|(&id, &site)| {
                let role = if self.behind(id, hit, end) {
                    "flank"
                } else if moved.contains(&id) {
                    "rotate"
                } else if self.pushed(id, hit.map_or(end, |h| h.from)) {
                    "push"
                } else if site != "Mid" && count(site) >= STACK {
                    "stack"
                } else {
                    "anchor"
                };
                json!({"player_id": pid(id), "role": role, "area": self.all.area(id, setup)})
            })
            .collect();
        json!({"setup": split.join("-"), "retake": self.retake(), "rotated": rotated, "roles": roles})
    }

    /// Metres on foot from where a side started.
    fn walked(&self, side: &str, id: Id, t: i64) -> Option<f64> {
        let watch = self.all.watch?;
        Some(watch.start_walks(side)?.get(&watch.place(id, tick(t))?)? / 100.0)
    }

    /// Whether a defender got behind the attackers during a hit.
    fn behind(&self, id: Id, hit: Option<&Phase>, end: i64) -> bool {
        let Some(hit) = hit else { return false };
        grid(hit.go, end + AFTER_MS).any(|t| {
            let line = hit.who.iter().filter(|who| self.attackers(t).contains(who));
            let line = line.filter_map(|&who| self.walked("attack", who, t));
            let line = habits::median(line.collect());
            let mine = self.walked("attack", id, t);
            // Closer to where the attackers came from than to where the defenders did.
            let own = self.walked("defense", id, t);
            let across = mine.zip(own).is_some_and(|(mine, own)| mine < own);
            self.defenders(t).contains(&id)
                && across
                && line
                    .zip(mine)
                    .is_some_and(|(line, mine)| mine + BEHIND_M < line)
        })
    }

    /// Whether a defender went past the middle of the map before the hit.
    fn pushed(&self, id: Id, until: i64) -> bool {
        grid(self.story.live, until).any(|t| {
            let walked = self
                .walked("attack", id, t)
                .zip(self.walked("defense", id, t));
            self.defenders(t).contains(&id)
                && walked.is_some_and(|(theirs, own)| theirs + BEHIND_M < own)
        })
    }

    /// Whether defenders came back to a planted site from outside it.
    fn retake(&self) -> bool {
        let Some((Some(name), planted)) = &self.plant else {
            return false;
        };
        let Some(site) = self.all.sites.iter().find(|s| s.name == *name) else {
            return false;
        };
        let away = self.defenders(*planted);
        let there = self.near(&away, *planted, site, NEAR_M);
        grid(*planted, self.story.end).any(|t| {
            let alive = self.defenders(t);
            let came = self.near(&alive, t, site, NEAR_M);
            came.iter().any(|id| !there.contains(id))
        })
    }

    fn read(&self) -> Play {
        let mut hits = self.hits();
        self.ends(&mut hits);
        // Stepping back and going again is still the same hit, and the wait before it a default.
        let mut i = 0;
        while i + 1 < hits.len() {
            let pulled = hits[i].outcome == Some(Outcome::PulledOut);
            if pulled && hits[i].site == hits[i + 1].site {
                hits.remove(i);
            } else {
                i += 1;
            }
        }
        // The last one alive looking around a site isn't a hit.
        hits.retain(|h| h.who.len() > 1 || !h.outcome.is_some_and(Outcome::left));
        let fakes = self.fakes(&hits);
        let faked: Vec<_> = fakes.iter().flat_map(|p| p.who.clone()).collect();
        for i in 0..hits.len() {
            let from = hits[i].from - FAKE_MS;
            let mut decoys = faked.clone();
            // Those still at a site the team had faked.
            let before = hits[..i].iter();
            let before = before.filter(|p| p.outcome == Some(Outcome::Fake) && p.to >= from);
            decoys.extend(before.flat_map(|p| p.who.clone()));
            hits[i].roles = self.roles(&hits[i], &decoys);
        }
        let main = hits.last().map(|h| (h.from, h.go, h.to));
        let mid = self.mid(&hits);
        let mut phases: Vec<_> = hits.into_iter().chain(fakes).chain(mid).collect();
        phases.extend(self.defaults(&phases));
        phases.sort_by_key(|p| (p.from, p.to));
        let hit = main.and_then(|(from, _, to)| {
            let mut hits = phases.iter().filter(|p| p.went() && !p.roles.is_empty());
            hits.find(|p| (p.from, p.to) == (from, to))
        });

        let live = self.story.live;
        let setup = (live + SETUP_MS).min(hit.map_or(self.until, |h| h.set));
        let mut positions = vec![self.position(setup, "Setup".into(), None)];
        for phase in phases.iter().filter(|p| p.went() && !p.roles.is_empty()) {
            if phase.set > setup {
                let label = match phase.kind {
                    "show" => format!("Outside {}", phase.site()),
                    _ => format!("At the {} hit", phase.site()),
                };
                positions.push(self.position(phase.set, label, Some(phase)));
            }
        }
        if let (Some((Some(site), t)), true) =
            (&self.plant, hit.is_some_and(|h| h.to - h.go > PAUSE_MS))
        {
            positions.push(self.position(*t, format!("{site} plant"), None));
        }

        let first = self
            .story
            .moments
            .iter()
            .find(|m| m.is_death())
            .map_or(self.until, |m| m.t);
        let calm = first.max(setup);
        let (roles, at) = match hit {
            Some(hit) => (hit.roles.clone(), hit.go),
            None => (self.spread(calm), calm),
        };
        let until = hit.map_or(self.until, |h| h.to);
        let deaths = self.story.moments.iter().filter(|m| m.is_death()).count();
        let style = match hit {
            Some(hit) if hit.kind == "show" => "default",
            Some(hit) => hit.style,
            None if deaths > 1 => "picks",
            None if self.until - live > SETUP_MS => "default",
            None => "none",
        };
        let doc = json!({
            "title": self.title(&phases, hit), "summary": self.summary(&phases, hit),
            "attackers": self.attack, "style": style, "site": hit.map(|h| h.site()),
            "phases": phases.iter().map(phase_doc).collect::<Vec<_>>(),
            "positions": positions,
            "roles": self.role_docs(&roles, at, until, hit),
            "defense": self.defense(hit, setup),
        });
        Play {
            round: self.story.number,
            phases,
            doc,
        }
    }

    /// What came before the last hit and is worth a word.
    fn before<'p>(&self, phases: &'p [Phase], hit: &Phase) -> Option<&'p Phase> {
        let earlier = || {
            phases
                .iter()
                .rev()
                .filter(|p| p.from <= hit.from && p.to <= hit.to)
        };
        let other = earlier().find(|p| {
            let same = p.from == hit.from && p.site == hit.site;
            p.went() && !same && (p.sure != Sure::Unclear || !p.roles.is_empty())
        });
        other
            .or_else(|| earlier().find(|p| p.kind == "mid"))
            .or_else(|| earlier().find(|p| p.kind == "default"))
    }

    /// Where most of the attackers fell in a round without a hit.
    fn stopped(&self) -> Option<String> {
        let mut fell: BTreeMap<String, usize> = BTreeMap::new();
        for id in self.attackers(self.story.live) {
            if let Some(t) = self.death(id).filter(|&t| t <= self.until) {
                *fell.entry(self.all.area(id, t)).or_default() += 1;
            }
        }
        let all: usize = fell.values().sum();
        let (area, most) = fell.into_iter().max_by_key(|(_, count)| *count)?;
        let named = !area.ends_with("side") && !area.ends_with("spawn");
        (named && most >= 2 && most * 2 >= all).then_some(area)
    }

    fn title(&self, phases: &[Phase], hit: Option<&Phase>) -> String {
        let Some(hit) = hit else {
            let won = self.story.winner.as_deref() == Some(self.attack);
            return match self.stopped() {
                _ if won => "Won on kills, no site hit".into(),
                Some(area) => format!("Stopped at {area}"),
                None => "Never got to a site".into(),
            };
        };
        let last = match hit.outcome {
            Some(o) if o.left() => hit.gone(),
            _ if hit.kind == "show" => {
                let way = hit.ways.first().map_or(hit.site(), |(name, _)| name);
                format!("Stopped at {way}")
            }
            _ => hit.label(),
        };
        let won = self.story.winner.as_deref() == Some(self.attack);
        let last = match hit.outcome {
            Some(o) if o.left() && won && self.before(phases, hit).is_none_or(|p| !p.went()) => {
                format!("{last}, won on kills")
            }
            _ => last,
        };
        let lower = |text: &str| {
            let words = ["Forced", "Left", "Showed", "Stopped"];
            words.iter().fold(text.to_owned(), |text, word| {
                text.replacen(word, &word.to_lowercase(), 1)
            })
        };
        match self.before(phases, hit) {
            Some(p) if p.went() => {
                let first = match p.outcome {
                    Some(o) if o.left() => p.gone(),
                    _ => format!("Stopped at {}", p.site()),
                };
                if p.site == hit.site && !hit.outcome.is_some_and(Outcome::left) {
                    return format!("{first}, then {} again", hit.site());
                }
                format!("{first}, then {}", lower(&last))
            }
            Some(p) if p.kind == "mid" => format!("Mid control, then {}", lower(&last)),
            Some(_) => format!("Default, then {}", lower(&last)),
            None => last,
        }
    }

    fn summary(&self, phases: &[Phase], hit: Option<&Phase>) -> String {
        let won = self.story.winner.as_deref() == Some(self.attack);
        let Some(hit) = hit else {
            let end = if won { "won it with kills" } else { "lost" };
            let at = self
                .stopped()
                .map_or_else(String::new, |area| format!(" Most fell at {area}."));
            return format!("The attackers never got a group to a site and {end}.{at}");
        };
        let went = |p: &Phase| {
            let ways: Vec<_> = p.ways.iter().map(|w| w.0.clone()).collect();
            format!(
                "{} went {} through {}",
                p.who.len(),
                p.site(),
                listed(&ways)
            )
        };
        let end = |p: &Phase| match p.outcome {
            Some(Outcome::Planted) if won => "planted and won the round".into(),
            Some(Outcome::Planted) => "planted, but lost the round".into(),
            Some(Outcome::Won) => "won the round there".into(),
            Some(Outcome::Wiped) => "died before the plant".to_owned(),
            Some(Outcome::Time) => "never got the spike down".into(),
            Some(Outcome::ForcedOff) if p.lost > 0 => format!("left after losing {}", p.lost),
            Some(Outcome::ForcedOff) => format!("left after taking {:.0} damage", p.damage),
            Some(Outcome::Fake) => "left without a fight".into(),
            _ if p.lost > 0 => format!("left after trading {} for {}", p.lost, p.killed),
            _ => "left without losing anyone".into(),
        };
        let last = format!("{} and {}.", went(hit), end(hit));
        match self.before(phases, hit) {
            Some(p) if p.went() && p.roles.is_empty() => {
                format!(
                    "{} used util at {} while the rest went {}. {last}",
                    p.who.len(),
                    p.site(),
                    hit.site()
                )
            }
            Some(p) if p.went() => format!("{} and {}. Then {last}", went(p), end(p)),
            Some(p) if p.kind == "mid" => format!("Took mid with {} first. {last}", p.who.len()),
            _ => last,
        }
    }
}

/// Why a team is said to have left, the main reason first.
fn reasons(hit: &Phase, left: &Left, next: Option<&str>) -> Vec<String> {
    let way = hit.ways.first().map_or(hit.site(), |(name, _)| name);
    let mut reasons = Vec::new();
    if left.lost > 0 {
        reasons.push(format!(
            "Lost {} at {way}, killed {}",
            left.lost, left.killed
        ));
    } else {
        reasons.push("Lost nobody".into());
        if left.killed > 0 {
            reasons.push(format!("Killed {}", left.killed));
        }
    }
    if left.damage >= LIGHT {
        reasons.push(format!("Took {:.0} damage", left.damage));
    }
    reasons.push(match left.facing {
        0 => "No defenders on site".into(),
        count => format!("{} there", plural(count, "defender")),
    });
    reasons.push(match left.on_site {
        0 => "Nobody went on site".into(),
        count => format!("{count} got on site"),
    });
    if left.util > 0 {
        let word = if left.util == 1 {
            "ability"
        } else {
            "abilities"
        };
        reasons.push(format!("Used {} {word}", left.util));
    }
    if let Some((ms, site)) = left.next_ms.zip(next) {
        reasons.push(format!(
            "Hit {site} {:.0} s later",
            (ms as f64 / 1000.0).max(0.0)
        ));
    }
    reasons
}

fn phase_doc(p: &Phase) -> Value {
    let way = |(name, ids): &(String, Vec<Id>)| json!({"name": name, "player_ids": ids.iter().map(|&id| pid(id)).collect::<Vec<_>>()});
    json!({
        "kind": p.kind, "site": p.site.as_ref().filter(|_| p.went()),
        "from_ms": p.from, "to_ms": p.to, "entrances": p.ways.iter().map(way).collect::<Vec<_>>(),
        "util": p.util, "lost": p.lost, "killed": p.killed, "damage_taken": p.damage.round() as i64,
        "on_site": p.on_site, "outcome": p.outcome.map(Outcome::name), "certainty": p.sure.name(),
        "reasons": p.reasons,
    })
}

/// Every round's play. `None` for a round whose sides aren't known, and nothing at all for a map
/// without a guide.
pub fn detect<'a>(
    input: &'a Inputs<'a>,
    watch: Option<&'a Watch<'a>>,
    stories: &'a [Story],
    insights: &Value,
) -> Vec<Play> {
    let Some(all) = Reader::new(input, watch, stories, insights) else {
        return Vec::new();
    };
    let read = |story: &'a Story| {
        let (attack, _) = story.sides.iter().find(|(_, side)| *side == "attack")?;
        let plant = all.plants.get(&story.number).cloned();
        // A plant with nobody left to stop it says nothing about the play.
        let won = |t: i64| {
            !alive_before(story, t)
                .iter()
                .any(|&id| team(input, id) != attack)
        };
        let plant = plant.filter(|p| !won(p.1));
        let last = story.moments.iter().rfind(|m| m.is_death()).map(|m| m.t);
        let over = last.filter(|&t| won(t + 1)).unwrap_or(story.end);
        let until = plant.as_ref().map_or(over, |p| p.1).min(story.end);
        let mut round = Round {
            all: &all,
            story,
            attack,
            idle: BTreeSet::new(),
            moved: BTreeMap::new(),
            until,
            plant,
        };
        let idle = |&id: &Id| {
            let until = round.death(id).unwrap_or(story.end).min(story.end);
            let start = all.at(id, story.live);
            let moved = |t: i64| Some(flat(start?, all.at(id, t)?) > IDLE_M);
            start.is_none()
                || (until - story.live >= IDLE_MS
                    && !grid(story.live, until).any(|t| moved(t) == Some(true)))
        };
        let idle = story.present.iter().copied().filter(|id| {
            // A defender who holds one spot is playing.
            team(input, *id) == attack && idle(id)
        });
        round.idle = idle.collect();
        let first = |&id: &Id| {
            let start = all.at(id, story.live)?;
            let moved = |&t: &i64| all.at(id, t).is_some_and(|p| flat(start, p) > IDLE_M);
            Some((id, grid(story.live, story.end).find(moved)?))
        };
        round.moved = story.present.iter().filter_map(first).collect();
        (!round.attackers(story.live).is_empty()).then(|| round.read())
    };
    stories.iter().filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_evidence_is_unclear() {
        let left = Left {
            lost: 1,
            killed: 1,
            damage: 150.0,
            on_site: 1,
            util: 3,
            facing: 2,
            alive: 4,
            ms: 10_000,
            next_ms: Some(15_000),
            direct: true,
            stayed: false,
            decoys: 0,
            fooled: 0,
        };
        assert_eq!(judge(&left), (Outcome::ForcedOff, Sure::Unclear));
        let ahead = Left { killed: 2, ..left };
        assert_eq!(judge(&ahead), (Outcome::PulledOut, Sure::Unclear));
        let calm = Left {
            lost: 0,
            killed: 0,
            damage: 0.0,
            ..ahead
        };
        // Util and going straight across are two of the four signs.
        assert_eq!(judge(&calm), (Outcome::Fake, Sure::Unclear));
        let fooled = Left { fooled: 2, ..calm };
        assert_eq!(judge(&fooled), (Outcome::Fake, Sure::Likely));
        // Standing there for long and then going is giving up, unless someone stays behind.
        let long = Left {
            ms: 45_000,
            ..fooled
        };
        assert_eq!(judge(&long), (Outcome::PulledOut, Sure::Likely));
        let stayed = Left {
            stayed: true,
            ..long
        };
        assert_eq!(judge(&stayed), (Outcome::Fake, Sure::Likely));
    }
}
