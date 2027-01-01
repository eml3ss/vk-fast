//! Where the app's sound goes, asked of the system only to be shown: nothing
//! about it is kept or followed while no one looks.

/// The device the sound comes out of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Its name as the system shows it.
    pub device: String,
    /// The rate it runs at, in Hz, when it is running.
    pub rate: Option<u32>,
}

/// Asks the system; takes a moment, so never on the UI thread.
pub fn route() -> Option<Route> {
    #[cfg(target_os = "linux")]
    {
        linux::route(None)
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        use cpal::traits::{DeviceTrait, HostTrait};
        // Playback follows the default device too.
        let device = cpal::default_host().default_output_device()?;
        Some(Route {
            device: device.description().ok()?.name().to_owned(),
            rate: device
                .default_output_config()
                .ok()
                .map(|config| config.sample_rate()),
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        rc::Rc,
        time::Duration,
    };

    use pipewire::{
        self as pw,
        core::CoreRc,
        main_loop::MainLoopRc,
        node::Node,
        properties::{PropertiesBox, properties},
        registry::GlobalObject,
        spa,
        types::ObjectType,
    };

    use super::super::linux::NODE_NAME;
    use super::Route;

    /// A server that does not answer by then is left alone.
    const TIMEOUT: Duration = Duration::from_secs(1);

    /// The nodes and links of the audio graph.
    pub(super) struct Graph<N> {
        pub nodes: HashMap<u32, (String, N)>,
        /// From one node to another.
        pub links: Vec<(u32, u32)>,
    }

    impl<N> Default for Graph<N> {
        fn default() -> Self {
            Self {
                nodes: HashMap::new(),
                links: Vec::new(),
            }
        }
    }

    impl<N> Graph<N> {
        /// What the app's own stream plays into.
        pub fn target(&self) -> Option<&N> {
            self.links
                .iter()
                .filter(|(from, _)| {
                    self.nodes
                        .get(from)
                        .is_some_and(|(name, _)| name == NODE_NAME)
                })
                .find_map(|(_, to)| self.nodes.get(to))
                .map(|(_, node)| node)
        }
    }

    /// Runs the loop until the server has answered everything asked so far.
    fn round_trip(mainloop: &MainLoopRc, core: &CoreRc) -> Option<()> {
        let answered = Rc::new(Cell::new(false));
        let seen = answered.clone();
        let (done_loop, error_loop) = (mainloop.clone(), mainloop.clone());
        let pending = core.sync(0).ok()?;
        let _listener = core
            .add_listener_local()
            .done(move |id, sequence| {
                if id == pw::core::PW_ID_CORE && sequence == pending {
                    seen.set(true);
                    done_loop.quit();
                }
            })
            .error(move |_, _, _, _| error_loop.quit())
            .register();
        mainloop.run();
        answered.get().then_some(())
    }

    /// Looks around the PipeWire server `remote`, the user's own by default:
    /// the stream's link leads to its device, which states its format.
    pub(super) fn route(remote: Option<&str>) -> Option<Route> {
        let mainloop = MainLoopRc::new(None).ok()?;
        let mut client = properties! {
            *pw::keys::APP_NAME => "VK Fast",
            *pw::keys::APP_ID => "vk-fast",
        };
        if let Some(remote) = remote {
            client.insert(*pw::keys::REMOTE_NAME, remote);
        }
        let context = pw::context::ContextRc::new(&mainloop, Some(client)).ok()?;
        let core = context.connect_rc(None).ok()?;
        let late_loop = mainloop.clone();
        let timer = mainloop.loop_().add_timer(move |_| late_loop.quit());
        timer.update_timer(Some(TIMEOUT), None).into_result().ok()?;

        let graph = Rc::new(RefCell::new(Graph::<GlobalObject<PropertiesBox>>::default()));
        let registry = core.get_registry_rc().ok()?;
        let seen = graph.clone();
        let _objects = registry
            .add_listener_local()
            .global(move |object| {
                let Some(props) = object.props else { return };
                match object.type_ {
                    ObjectType::Node => {
                        let name = props.get(*pw::keys::NODE_NAME).unwrap_or_default();
                        let node = (name.to_owned(), object.to_owned());
                        seen.borrow_mut().nodes.insert(object.id, node);
                    }
                    ObjectType::Link => {
                        let end = |key: &str| props.get(key)?.parse::<u32>().ok();
                        if let Some(link) =
                            end(*pw::keys::LINK_OUTPUT_NODE).zip(end(*pw::keys::LINK_INPUT_NODE))
                        {
                            seen.borrow_mut().links.push(link);
                        }
                    }
                    _ => (),
                }
            })
            .register();
        round_trip(&mainloop, &core)?;

        let graph = graph.borrow();
        let target = graph.target()?;
        let props = target.props.as_ref()?;
        let device: &str = [
            *pw::keys::NODE_DESCRIPTION,
            *pw::keys::NODE_NICK,
            *pw::keys::NODE_NAME,
        ]
        .into_iter()
        .find_map(|key| props.get(key).filter(|name| !name.is_empty()))?;
        let rate = Rc::new(Cell::new(None));
        if let Ok(node) = registry.bind::<Node, _>(target) {
            let found = rate.clone();
            let _params = node
                .add_listener_local()
                .param(move |_, _, _, _, param| {
                    let mut info = spa::param::audio::AudioInfoRaw::new();
                    if param.is_some_and(|param| info.parse(param).is_ok()) && info.rate() > 0 {
                        found.set(Some(info.rate()));
                    }
                })
                .register();
            node.enum_params(0, Some(spa::param::ParamType::Format), 0, 1);
            // Without an answer the name alone is still worth showing.
            let _ = round_trip(&mainloop, &core);
        }
        Some(Route {
            device: device.to_owned(),
            rate: rate.get(),
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_apps_link_leads_to_its_device() {
            let mut graph = Graph::default();
            assert_eq!(graph.target(), None);
            for (id, name) in [(30, "speakers"), (31, NODE_NAME), (32, "headphones")] {
                graph.nodes.insert(id, (name.to_owned(), id));
            }
            graph.nodes.insert(40, ("another player".into(), 40));
            assert_eq!(graph.target(), None);
            // Another app's link, one to a node not listed, then its own.
            graph.links = vec![(40, 30), (31, 99), (31, 32), (31, 32)];
            assert_eq!(graph.target(), Some(&32));
        }

        #[test]
        fn a_server_that_never_answers_or_is_not_there_gives_nothing_in_time() {
            let directory = tempfile::tempdir().unwrap();
            let socket = directory.path().join("pipewire-0");
            assert!(route(socket.to_str()).is_none());
            let _server = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let started = std::time::Instant::now();
            assert!(route(socket.to_str()).is_none());
            assert!(started.elapsed() < Duration::from_secs(20));
        }

        /// By hand, with the app playing: prints no name.
        #[test]
        #[ignore = "looks at this computer's own PipeWire"]
        fn the_real_device_of_the_playing_app() {
            let started = std::time::Instant::now();
            let found = route(None);
            println!(
                "device_letters={:?} rate={:?} in {:?}",
                found.as_ref().map(|route| route.device.chars().count()),
                found.as_ref().and_then(|route| route.rate),
                started.elapsed()
            );
        }
    }
}
