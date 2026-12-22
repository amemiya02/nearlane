//! DNS-SD for systems where apps may use multicast directly.

use std::io;

use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use tracing::warn;

use crate::{Advertisement, Event, SERVICE_TYPE, Sighting};

pub(crate) struct Backend {
    daemon: ServiceDaemon,
    published: Mutex<Option<String>>,
}

fn domain() -> String {
    format!("{SERVICE_TYPE}.local.")
}

impl Backend {
    pub fn start(events: UnboundedSender<Event>) -> io::Result<Self> {
        let daemon = ServiceDaemon::new().map_err(io::Error::other)?;
        // The transport listens on IPv4 only.
        daemon.disable_interface(vec![IfKind::LoopbackV4, IfKind::IPv6]).map_err(io::Error::other)?;
        let found = daemon.browse(&domain()).map_err(io::Error::other)?;
        tokio::spawn(async move {
            let label = |fullname: &str| fullname.split('.').next().unwrap_or_default().to_owned();
            while let Ok(event) = found.recv_async().await {
                let event = match event {
                    ServiceEvent::ServiceResolved(service) => {
                        let txt = service.txt_properties.iter();
                        let sighting = Sighting {
                            port: service.port,
                            txt: txt.map(|p| (p.key().to_owned(), p.val_str().to_owned())).collect(),
                            addresses: service.get_addresses_v4().into_iter().collect(),
                        };
                        Event::Seen(label(&service.fullname), sighting)
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => Event::Gone(label(&fullname)),
                    _ => continue,
                };
                if events.send(event).is_err() {
                    return;
                }
            }
        });
        Ok(Self { daemon, published: Mutex::default() })
    }

    pub fn advertise(&self, advertisement: Option<Advertisement>) {
        let mut published = self.published.lock();
        let info = advertisement.map(|ad| {
            let host = format!("{}.local.", ad.label);
            ServiceInfo::new(&domain(), &ad.label, &host, "", ad.port, &ad.txt[..]).map(ServiceInfo::enable_addr_auto)
        });
        let result = info.transpose().and_then(|info| {
            let name = info.as_ref().map(|info| info.get_fullname().to_owned());
            if let Some(old) = published.take_if(|old| Some(&*old) != name.as_ref()) {
                self.daemon.unregister(&old)?;
            }
            if let Some(info) = info {
                self.daemon.register(info)?;
                *published = name;
            }
            Ok(())
        });
        if let Err(err) = result {
            warn!("cannot announce this device: {err}");
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.advertise(None);
        let _ = self.daemon.shutdown();
    }
}
