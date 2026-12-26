use pitwall_core::Snapshot;
use pitwall_core::snapshot::{Cost, CostBasis, Os, Port, Process, Session, TokenTotals};
use pitwall_core::units::{Bytes, Cores, Pid, UnixMillis, Usd};

use super::*;
use crate::tui::History;
use crate::tui::errands::{About, Stage};
use crate::tui::screens::testing::{config, fixture, sweep};
use crate::tui::ui::Size;
use crate::tui::ui::testing::Bench;

struct Rig {
    snapshot: Snapshot,
    history: History,
    state: State,
    bench: Bench,
    size: Size,
}

impl Rig {
    fn open(project: &str) -> Self {
        Self::with(fixture(), project)
    }

    fn with(snapshot: Snapshot, project: &str) -> Self {
        let named = |s: &&Session| session_name(s) == project;
        let agent = snapshot.sessions.iter().find(named).unwrap().agent;
        let mut rig = Self {
            snapshot,
            history: History::default(),
            state: State {
                agent: Some(agent),
                ..State::default()
            },
            bench: Bench::new(200, 66),
            size: Size::of(204, 50),
        };
        rig.send(Msg::Shown);
        rig.state.browser = None;
        rig
    }

    fn send(&mut self, msg: Msg) -> Option<Action> {
        let config = config();
        let world = World {
            snapshot: &self.snapshot,
            history: &self.history,
            config: &config,
            me: 501,
        };
        update(&mut self.state, msg, &world)
    }

    fn told(&mut self, about: About, stage: Stage, said: &str) {
        let said = said.into();
        self.send(Msg::Told(News { about, stage, said }));
    }

    fn screen(&mut self) -> String {
        let config = config();
        let world = World {
            snapshot: &self.snapshot,
            history: &self.history,
            config: &config,
            me: 501,
        };
        let area = self.bench.buf.area;
        let state = &self.state;
        self.bench
            .draw(self.size, |ui| draw(ui, area, state, &world));
        self.bench.text()
    }

    fn click(&mut self, label: &str) -> Option<Action> {
        let screen = self.screen();
        let spot = screen.lines().zip(0u16..).find_map(|(line, y)| {
            let byte = line.find(label)?;
            Some((text::width(&line[..byte]), y))
        });
        let (x, y) = spot.unwrap_or_else(|| panic!("no {label:?} on screen:\n{screen}"));
        let target = self.bench.hits.at(x, y);
        match target.map(|target| target.action.clone())? {
            Action::OneSession(msg) => self.send(msg),
            shell => Some(shell),
        }
    }

    fn session(&mut self) -> &mut Session {
        let agent = self.state.agent;
        let sessions = std::sync::Arc::make_mut(&mut self.snapshot.sessions);
        sessions
            .iter_mut()
            .find(|s| Some(s.agent) == agent)
            .unwrap()
    }

    fn start(&mut self, pid: u32, exe: &str, args: &str) -> ProcKey {
        let key = ProcKey {
            pid: Pid(pid),
            start: 1_797_999_000_000_000,
        };
        let like = self.snapshot.processes.rows[0].clone();
        let rows = &mut self.snapshot.processes.rows;
        rows.push(Process {
            key,
            exe: exe.into(),
            args: Some(args.into()),
            cpu: Cores(0.28),
            mem: Bytes(3 << 20),
            ..like
        });
        rows.sort_by_key(|row| row.key);
        self.session().descendants.push(key);
        key
    }
}

fn row<'s>(screen: &'s str, label: &str) -> &'s str {
    let found = screen.lines().find(|line| line.contains(label));
    found.unwrap_or_else(|| panic!("no {label:?} on screen:\n{screen}"))
}

#[test]
fn fits_every_size() {
    for index in [0, 3] {
        sweep(|ui, area, world| {
            let agent = world.snapshot.sessions.get(index).map(|s| s.agent);
            let mut state = State {
                agent,
                ..State::default()
            };
            update(&mut state, Msg::Shown, world);
            draw(ui, area, &state, world);
        });
    }
}

#[test]
fn it_says_what_the_agent_needs_and_goes_to_its_terminal() {
    let mut rig = Rig::open("pitwall");
    let agent = rig.state.agent.unwrap();
    let screen = rig.screen();
    assert!(screen.contains("pitwall is asking for permission"));
    assert!(screen.contains("Codex, on the main branch."));
    assert_eq!(rig.click("Go to it in Rex"), Some(Action::Jump(agent)));
}

#[test]
fn how_the_jump_stands_is_said_under_the_button_and_only_for_its_own_agent() {
    let mut rig = Rig::open("pitwall");
    let agent = rig.state.agent.unwrap();
    rig.told(About::Jump(agent), Stage::Busy, "Switching to Rex…");
    rig.send(Msg::Shown);
    assert!(rig.screen().contains("Switching to Rex…"));
    let missed = "pitwall couldn't switch to it. It did not answer in time.";
    rig.told(About::Jump(agent), Stage::Failed, missed);
    let screen = rig.screen();
    assert!(screen.contains(missed) && !screen.contains("Switching"));
    let other = rig.snapshot.sessions.iter().find(|s| s.agent != agent);
    let other = other.unwrap().agent;
    rig.told(About::Jump(other), Stage::Done, "Brought its tab");
    assert!(!rig.screen().contains("Brought its tab"));
}

#[test]
fn helper_shells_share_a_row_until_it_is_clicked() {
    let mut rig = Rig::open("shop");
    for pid in [5001, 5002, 5003] {
        rig.start(pid, "zsh", "");
    }
    let screen = rig.screen();
    let folded = row(&screen, "3 helper shells");
    assert!(folded.contains("6%") && folded.contains("9 MB"), "{folded}");
    assert_eq!(screen.matches("  3 MB").count(), 0);
    rig.click("3 helper shells");
    assert_eq!(rig.screen().matches("  3 MB").count(), 3);
    rig.click("3 helper shells");
    assert_eq!(rig.screen().matches("  3 MB").count(), 0);
}

#[test]
fn the_rows_add_up_to_the_session() {
    let mut rig = Rig::open("shop");
    for pid in [5001, 5002] {
        rig.start(pid, "zsh", "");
        rig.start(pid + 100, "npx", "@modelcontextprotocol/server-github");
    }
    let screen = rig.screen();
    assert!(row(&screen, "Claude itself").contains("584 MB"));
    assert!(row(&screen, "Dev server").contains("240 MB"));
    assert!(row(&screen, "3 tool servers").contains("96 MB"));
    assert!(row(&screen, "2 helper shells").contains("6 MB"));
    let total = screen.lines().any(|line| line.contains("926 MB"));
    assert!(total, "the card at the top shows the sum:\n{screen}");
}

#[test]
fn a_click_on_a_row_picks_it_and_stop_asks_about_that_one_only() {
    let mut rig = Rig::open("shop");
    let vite = rig.session().descendants[0];
    let cargo = rig.start(5001, "cargo", "test");
    assert_eq!(rig.click(" Stop  "), Some(Action::AskStop(vec![vite])));
    let title = "Tests";
    assert_eq!(rig.click(title), None);
    assert_eq!(rig.click(" Stop  "), Some(Action::AskStop(vec![cargo])));
    let order: Vec<Action> = rig.bench.hits.order().into_iter().cloned().collect();
    let at = |action: &Action| order.iter().position(|a| a == action).unwrap();
    let picked = at(&Action::OneSession(Msg::Pick(cargo)));
    assert_eq!(
        picked + 1,
        at(&Action::AskStop(vec![cargo])),
        "Down reaches Stop"
    );

    rig.snapshot.processes.rows.retain(|p| p.key != cargo);
    assert_eq!(rig.click(" Stop  "), Some(Action::AskStop(vec![vite])));
}

#[test]
fn stopping_the_session_asks_about_the_agent() {
    let mut rig = Rig::open("shop");
    let agent = rig.state.agent.unwrap();
    assert!(
        rig.screen()
            .contains("Stops Claude and the 2 programs it started.")
    );
    let ask = Some(Action::AskStop(vec![agent]));
    assert_eq!(rig.click("Stop session"), ask);
    let mut ended = Rig::open("blog");
    let agent = ended.state.agent.unwrap();
    let screen = ended.screen();
    assert!(screen.contains("blog has ended") && screen.contains("It left 1 program on."));
    assert!(!screen.contains("Go to it") && !screen.contains("Stop session"));
    let ask = Some(Action::AskStop(vec![agent]));
    assert_eq!(ended.click("Stop what it left"), ask);
}

#[test]
fn a_session_that_goes_away_is_named_and_offers_the_way_back() {
    let mut rig = Rig::open("shop");
    rig.screen();
    let agent = rig.state.agent;
    std::sync::Arc::make_mut(&mut rig.snapshot.sessions).retain(|s| Some(s.agent) != agent);
    assert!(rig.screen().contains("shop has ended"));
    assert_eq!(rig.click("See all agents"), Some(Action::Go(View::Agents)));
    assert_eq!(rig.click("← Back"), Some(Action::Back));
}

#[test]
fn an_address_says_who_can_reach_it() {
    let mut rig = Rig::open("shop");
    assert!(rig.screen().matches("Only on this Mac").count() == 2);
    std::sync::Arc::make_mut(&mut rig.snapshot.host).os = Os::Linux;
    let vite = rig.session().descendants[0];
    rig.session()
        .ports
        .push(Port::new(3000, "0.0.0.0".parse().unwrap(), vite));
    let screen = rig.screen();
    assert_eq!(screen.matches("localhost:3000").count(), 1, "{screen}");
    assert!(screen.contains("Open to your network"));
    assert!(screen.contains("Only on this computer"));
}

#[test]
fn visit_opens_the_address_and_is_drawn_only_when_it_can() {
    let mut rig = Rig::open("shop");
    assert!(!rig.screen().contains("Visit"), "there is no browser");
    rig.state.browser = Some("/browser".into());
    let agent = rig.state.agent.unwrap();
    let visit = Action::Visit(agent, 3000, "/browser".into());
    assert_eq!(rig.click("Visit"), Some(visit));
    for (stage, said) in [
        (Stage::Busy, "Opening localhost:3000…"),
        (Stage::Failed, "Couldn't open localhost:3000"),
    ] {
        rig.told(About::Visit(agent, 3000), stage, said);
        assert!(rig.screen().contains(said));
    }
    for port in &mut rig.session().ports {
        port.owner = agent;
    }
    let screen = rig.screen();
    assert!(screen.contains("Port 3000, used by Claude"), "{screen}");
    assert!(!screen.contains("Visit"));
}

#[test]
fn a_browser_is_used_only_where_the_user_would_see_it() {
    let none = |_: &str| None;
    let over_ssh = |name: &str| (name == "SSH_CONNECTION").then(|| "10.0.0.2 22".to_owned());
    let open = PathBuf::from("/usr/bin/open");
    assert_eq!(web::browser(Os::Macos, none), Some(open));
    assert_eq!(web::browser(Os::Macos, over_ssh), None);
    assert_eq!(web::browser(Os::Linux, none), None);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("xdg-open"), "").unwrap();
    let desktop = |name: &str| match name {
        "DISPLAY" => Some(":0".to_owned()),
        "PATH" => Some(dir.path().display().to_string()),
        _ => None,
    };
    let found = Some(dir.path().join("xdg-open"));
    assert_eq!(web::browser(Os::Linux, desktop), found);
}

#[test]
fn the_cost_is_split_only_when_the_parts_add_up_to_it() {
    let mut rig = Rig::open("shop");
    let screen = rig.screen();
    assert!(screen.contains("Estimate $3.41"));
    let written = row(&screen, "Written");
    assert!(
        written.contains("9,120") && !written.contains('$'),
        "{written}"
    );
    let cost = Cost {
        usd: Usd(228_000 + 725_000 + 600_000 + 91_250),
        basis: CostBasis::PriceTable,
    };
    rig.session().transcript.as_mut().unwrap().cost = Some(cost);
    let screen = rig.screen();
    assert!(screen.contains("Estimate $1.64"));
    assert!(row(&screen, "Written").contains("$0.23"));
    assert!(row(&screen, "Read again, cheaper").contains("$0.73"));
    assert!(row(&screen, "Stored to read again").contains("$0.60"));

    for columns in [116, 121, 125, 128, 76, 96] {
        rig.bench = Bench::new(columns, 64);
        let screen = rig.screen();
        for (name, full, short) in [
            ("Written by Claude", "9,120", "9K"),
            ("Stored to read again", "96,000", "96K"),
        ] {
            let line = row(&screen, name);
            assert!(line.contains(full) || line.contains(short), "{line}");
        }
    }
}

#[test]
fn a_cost_that_is_not_known_says_why() {
    let mut rig = Rig::open("pitwall");
    let screen = rig.screen();
    assert!(screen.contains("Not known"));
    let transcript = rig.session().transcript.as_mut().unwrap();
    transcript.unpriced = vec!["new-model".into()];
    assert!(rig.screen().contains("No price for new-model."));
    rig.session().transcript = None;
    let screen = rig.screen();
    assert!(screen.contains("pitwall can't see how much Codex has used"));
    assert!(!screen.contains('$'));
}

#[test]
fn a_cost_without_a_price_for_every_model_says_at_least() {
    let mut rig = Rig::open("shop");
    let transcript = rig.session().transcript.as_mut().unwrap();
    transcript.unpriced = vec!["new-model".into()];
    transcript.today.as_mut().unwrap().unpriced = vec!["new-model".into()];
    let screen = rig.screen();
    assert!(screen.contains("at least $1.48"), "{screen}");
    assert!(screen.contains("At least $3.41"), "{screen}");
    assert!(screen.contains("No price for new-model"), "{screen}");
}

#[test]
fn a_cost_is_never_final_while_the_transcript_is_being_read() {
    let mut rig = Rig::open("shop");
    assert!(rig.screen().contains("Cost today"));
    rig.session().reading_transcript = true;
    let screen = rig.screen();
    assert!(screen.contains("at least $1.48"), "{screen}");
    assert!(screen.contains("At least $3.41"), "{screen}");
    assert!(screen.contains("still reading"), "{screen}");

    let transcript = rig.session().transcript.as_mut().unwrap();
    transcript.tokens = TokenTotals::default();
    let today = transcript.today.as_mut().unwrap();
    for cost in [&mut transcript.cost, &mut today.cost] {
        cost.as_mut().unwrap().usd = Usd(0);
    }
    let screen = rig.screen();
    assert!(screen.contains("Still adding up"), "{screen}");
    assert!(!screen.contains('$'), "{screen}");
    rig.session().reading_transcript = false;
    let screen = rig.screen();
    assert!(screen.contains("Estimate $0.00"), "{screen}");
}

#[test]
fn the_charts_say_the_most_it_used() {
    let mut rig = Rig::open("shop");
    let agent = rig.state.agent.unwrap();
    let past = rig.history.sessions.entry(agent).or_default();
    for (second, cores) in [(0, 0.7), (1, 2.8), (2, 1.4)] {
        past.cpu.push(UnixMillis(second * 1000), cores);
        past.memory.push(UnixMillis(second * 1000), 1e9);
    }
    let screen = rig.screen();
    assert!(row(&screen, "2 seconds ago").contains("now"));
    assert!(row(&screen, "1.0 GB ").contains("20%"), "{screen}");
    let most = "The most was 20% in the last 2 seconds.";
    assert!(screen.contains(most), "{screen}");
}

#[test]
fn stopping_names_the_other_agents_and_the_unsaved_work_the_dialog_lists() {
    let mut rig = Rig::open("shop");
    let agent = rig.state.agent.unwrap();
    let other = Rig::open("pitwall").state.agent.unwrap();
    let rows = &mut rig.snapshot.processes.rows;
    let child = rows.iter_mut().find(|row| row.key == other).unwrap();
    child.ppid = agent.pid;
    child.key.start = agent.start + 1;
    let child = child.key;
    let sessions = std::sync::Arc::make_mut(&mut rig.snapshot.sessions);
    sessions
        .iter_mut()
        .find(|s| s.agent == other)
        .unwrap()
        .agent = child;
    rig.start(5001, "Code", "");
    let plan = crate::tui::actions::plan(501, &rig.snapshot, &[agent]).unwrap();
    let programs = plan.targets().len() - 1;
    let screen = rig.screen();
    let said = format!("the {programs} programs it started, 1 other agent");
    assert!(screen.contains(&said), "{screen}");
    assert!(screen.contains("Unsaved work"), "{screen}");
}
