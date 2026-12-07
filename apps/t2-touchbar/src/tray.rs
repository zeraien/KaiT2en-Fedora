// SPDX-License-Identifier: GPL-3.0-or-later

//! The apps' system tray icons for the tray row: a StatusNotifierHost that
//! follows the items the desktop's StatusNotifierWatcher (Plasma's kded, or
//! the tray of a bar) knows, and activates them on a tap.
//!
//! Only app items exist on the bus. Plasma's own tray widgets (network,
//! battery, volume, ...) are drawn inside plasmashell and never appear here.

use std::{
    collections::HashMap,
    io::Write,
    os::unix::net::UnixStream,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use zbus::blocking::{Connection, MessageIterator, connection::Builder, fdo::DBusProxy};
use zbus::zvariant::{OwnedValue, Value};
use zbus::{MatchRule, message::Type};

use crate::icons::{self, Lookup, RawPixmap, TrayIcon};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const DEFAULT_ITEM_PATH: &str = "/StatusNotifierItem";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// A hung app must not stall the tray thread for long, nor a tap.
const CALL_TIMEOUT: Duration = Duration::from_millis(500);
/// How long to wait before looking for a watcher again, for example while
/// the desktop is still starting.
const RETRY: Duration = Duration::from_secs(3);

/// A tray item as the row shows it.
#[derive(Clone, Debug)]
pub struct TrayItem {
    /// Bus name and object path to call, as registered with the watcher.
    pub service: String,
    pub path: String,
    pub title: String,
    pub icon: Option<TrayIcon>,
}

/// Sends what a tap on a tray key does. Calls run on their own thread, so a
/// slow app never delays the Touch Bar.
#[derive(Default)]
pub struct Tray {
    connection: Option<Connection>,
}

impl Tray {
    pub fn activate(&mut self, item: &TrayItem) {
        let connection = match self.connection() {
            Ok(connection) => connection.clone(),
            Err(error) => {
                eprintln!("kait2en-touchbar: tray: {error:#}");
                return;
            }
        };
        let (service, path) = (item.service.clone(), item.path.clone());
        let spawned = thread::Builder::new()
            .name("tray-activate".to_owned())
            .spawn(move || {
                // The position is where a menu or window would open; the bar
                // is not on the screen, so there is none to give.
                let result = connection.call_method(
                    Some(service.as_str()),
                    path.as_str(),
                    Some(ITEM),
                    "Activate",
                    &(0i32, 0i32),
                );
                if let Err(error) = result {
                    eprintln!("kait2en-touchbar: activate {service}{path}: {error}");
                }
            });
        if let Err(error) = spawned {
            eprintln!("kait2en-touchbar: tray: {error}");
        }
    }

    fn connection(&mut self) -> Result<&Connection> {
        if self.connection.is_none() {
            self.connection = Some(Builder::session()?.method_timeout(CALL_TIMEOUT).build()?);
        }
        Ok(self
            .connection
            .as_ref()
            .expect("connection was just created"))
    }
}

/// Reports the visible tray items, in the watcher's order, whenever they or
/// their icons change. Icons are decoded here at `side` pixels.
pub fn watch(side: u32) -> Result<(Receiver<Vec<TrayItem>>, UnixStream)> {
    let (sender, receiver) = mpsc::channel();
    let (mut wake_writer, wake_reader) = UnixStream::pair()?;
    thread::Builder::new()
        .name("tray".to_owned())
        .spawn(move || {
            let mut lookup = Lookup::new();
            let mut reported = false;
            loop {
                match listen(&sender, &mut wake_writer, &mut lookup, side) {
                    // The receiver is gone: the daemon is stopping.
                    Ok(()) => return,
                    Err(error) => {
                        if !reported {
                            eprintln!("kait2en-touchbar: tray: {error:#}");
                            reported = true;
                        }
                        // The row empties while no watcher is there.
                        if sender.send(Vec::new()).is_err() {
                            return;
                        }
                        let _ = wake_writer.write_all(&[1]);
                        thread::sleep(RETRY);
                    }
                }
            }
        })?;
    Ok((receiver, wake_reader))
}

/// A registered item and what was last read from it.
struct Entry {
    /// The address the watcher lists, `service` or `service/path`.
    address: String,
    /// The unique bus name its signals come from.
    owner: String,
    path: String,
    visible: bool,
    item: TrayItem,
}

struct Host<'a> {
    connection: &'a Connection,
    bus: DBusProxy<'a>,
    lookup: &'a mut Lookup,
    side: u32,
    entries: Vec<Entry>,
}

impl Host<'_> {
    fn add(&mut self, address: &str) {
        if self.entries.iter().any(|entry| entry.address == address) {
            return;
        }
        let (service, path) = split_address(address);
        let Ok(name) = zbus::names::BusName::try_from(service.as_str()) else {
            eprintln!("kait2en-touchbar: tray item {address}: invalid bus name");
            return;
        };
        // Gone again before it could be read.
        let Ok(owner) = self.bus.get_name_owner(name) else {
            return;
        };
        let mut entry = Entry {
            address: address.to_owned(),
            owner: owner.to_string(),
            path: path.clone(),
            visible: false,
            item: TrayItem {
                service,
                path,
                title: String::new(),
                icon: None,
            },
        };
        self.refresh(&mut entry);
        self.entries.push(entry);
    }

    fn refresh(&mut self, entry: &mut Entry) {
        let properties = match get_all(self.connection, &entry.item.service, &entry.path) {
            Ok(properties) => properties,
            Err(error) => {
                eprintln!("kait2en-touchbar: tray item {}: {error:#}", entry.address);
                entry.visible = false;
                return;
            }
        };
        let text = |name: &str| {
            properties
                .get(name)
                .and_then(|value| String::try_from(value.clone()).ok())
                .unwrap_or_default()
        };
        let status = text("Status");
        let attention = status == "NeedsAttention";
        entry.visible = status != "Passive";
        let title = text("Title");
        entry.item.title = if title.is_empty() { text("Id") } else { title };
        let theme_path = text("IconThemePath");
        let mut candidates = Vec::new();
        if attention {
            candidates.push((
                text("AttentionIconName"),
                pixmaps(&properties, "AttentionIconPixmap"),
            ));
        }
        candidates.push((text("IconName"), pixmaps(&properties, "IconPixmap")));
        entry.item.icon = candidates.into_iter().find_map(|(name, raw)| {
            // A named icon wins, as in the Plasma tray.
            self.lookup
                .find(&name, &theme_path, self.side)
                .and_then(|path| match icons::load_file(&path, self.side) {
                    Ok(icon) => Some(icon),
                    Err(error) => {
                        eprintln!("kait2en-touchbar: tray icon {}: {error:#}", path.display());
                        None
                    }
                })
                .or_else(|| icons::from_raw(&raw, self.side))
        });
    }

    fn visible(&self) -> Vec<TrayItem> {
        self.entries
            .iter()
            .filter(|entry| entry.visible)
            .map(|entry| entry.item.clone())
            .collect()
    }
}

fn listen(
    sender: &Sender<Vec<TrayItem>>,
    wake: &mut UnixStream,
    lookup: &mut Lookup,
    side: u32,
) -> Result<()> {
    let connection = Builder::session()?
        .method_timeout(CALL_TIMEOUT)
        .build()
        .context("connect session bus")?;
    let iterator = MessageIterator::from(&connection);
    let bus = DBusProxy::new(&connection)?;
    for rule in [
        MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(WATCHER)?
            .build(),
        MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(ITEM)?
            .build(),
        // The watcher restarting, with Plasma for example.
        MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")?
            .interface("org.freedesktop.DBus")?
            .member("NameOwnerChanged")?
            .arg(0, WATCHER)?
            .build(),
    ] {
        bus.add_match_rule(rule)?;
    }

    // Registering as a host tells apps that their icon is shown somewhere.
    let host_name = format!("org.kde.StatusNotifierHost-{}-kait2en", std::process::id());
    connection.request_name(host_name.as_str())?;
    connection
        .call_method(
            Some(WATCHER),
            WATCHER_PATH,
            Some(WATCHER),
            "RegisterStatusNotifierHost",
            &(host_name.as_str(),),
        )
        .context("no StatusNotifierWatcher on the session bus")?;
    let registered: Vec<String> = property(&connection, "RegisteredStatusNotifierItems")?;
    let watcher_owner = bus
        .get_name_owner(WATCHER.try_into()?)
        .context("watcher has no owner")?
        .to_string();

    let mut host = Host {
        connection: &connection,
        bus,
        lookup,
        side,
        entries: Vec::new(),
    };
    for address in registered {
        host.add(&address);
    }
    let mut shown = host.visible();
    if !send(sender, wake, shown.clone()) {
        return Ok(());
    }

    for message in iterator {
        let message = message?;
        if message.message_type() != Type::Signal {
            continue;
        }
        let header = message.header();
        let (Some(interface), Some(member)) = (header.interface(), header.member()) else {
            continue;
        };
        let sender_name = header.sender().map(ToString::to_string).unwrap_or_default();
        match (interface.as_str(), member.as_str()) {
            ("org.freedesktop.DBus", "NameOwnerChanged") => {
                return Err(anyhow!("StatusNotifierWatcher changed owner"));
            }
            (WATCHER, "StatusNotifierItemRegistered") if sender_name == watcher_owner => {
                if let Ok(address) = message.body().deserialize::<String>() {
                    host.add(&address);
                }
            }
            (WATCHER, "StatusNotifierItemUnregistered") if sender_name == watcher_owner => {
                if let Ok(address) = message.body().deserialize::<String>() {
                    host.entries.retain(|entry| entry.address != address);
                }
            }
            (ITEM, _) => {
                let path = header.path().map(ToString::to_string).unwrap_or_default();
                let Some(index) = host
                    .entries
                    .iter()
                    .position(|entry| entry.owner == sender_name && entry.path == path)
                else {
                    continue;
                };
                let mut entry = host.entries.remove(index);
                host.refresh(&mut entry);
                host.entries.insert(index, entry);
            }
            _ => continue,
        }
        let visible = host.visible();
        if !same_items(&visible, &shown) {
            shown = visible;
            if !send(sender, wake, shown.clone()) {
                return Ok(());
            }
        }
    }
    Err(anyhow!("session bus iterator ended"))
}

/// Sends a snapshot. Returns false once the receiver is gone.
fn send(sender: &Sender<Vec<TrayItem>>, wake: &mut UnixStream, items: Vec<TrayItem>) -> bool {
    if sender.send(items).is_err() {
        return false;
    }
    let _ = wake.write_all(&[1]);
    true
}

/// Apps resend their icon often (tooltips, unread counters), mostly
/// unchanged; only a visible difference redraws the row.
fn same_items(a: &[TrayItem], b: &[TrayItem]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.service == b.service
                && a.path == b.path
                && a.title == b.title
                && match (&a.icon, &b.icon) {
                    (Some(a), Some(b)) => {
                        a.monochrome == b.monochrome && a.pixmap.data() == b.pixmap.data()
                    }
                    (None, None) => true,
                    _ => false,
                }
        })
}

/// `:1.42/StatusNotifierItem`, `org.kde.StatusNotifierItem-1-1` or
/// `:1.42/org/ayatana/NotificationItem/app` into bus name and path.
fn split_address(address: &str) -> (String, String) {
    match address.find('/') {
        Some(slash) => (address[..slash].to_owned(), address[slash..].to_owned()),
        None => (address.to_owned(), DEFAULT_ITEM_PATH.to_owned()),
    }
}

fn get_all(
    connection: &Connection,
    service: &str,
    path: &str,
) -> Result<HashMap<String, OwnedValue>> {
    Ok(connection
        .call_method(Some(service), path, Some(PROPERTIES), "GetAll", &(ITEM,))?
        .body()
        .deserialize()?)
}

fn property<T>(connection: &Connection, name: &str) -> Result<T>
where
    T: TryFrom<OwnedValue>,
    <T as TryFrom<OwnedValue>>::Error: Into<zbus::zvariant::Error>,
{
    let value: OwnedValue = connection
        .call_method(
            Some(WATCHER),
            WATCHER_PATH,
            Some(PROPERTIES),
            "Get",
            &(WATCHER, name),
        )?
        .body()
        .deserialize()?;
    T::try_from(value).map_err(|error| anyhow!("watcher property {name}: {}", error.into()))
}

fn pixmaps(properties: &HashMap<String, OwnedValue>, name: &str) -> Vec<RawPixmap> {
    let Some(value) = properties.get(name) else {
        return Vec::new();
    };
    let Value::Array(array) = unwrap_variant(value) else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|entry| match unwrap_variant(entry) {
            Value::Structure(fields) => match fields.fields() {
                [width, height, data] => {
                    let (Value::I32(width), Value::I32(height), Value::Array(data)) =
                        (unwrap_variant(width), unwrap_variant(height), unwrap_variant(data))
                    else {
                        return None;
                    };
                    let bytes = data
                        .iter()
                        .map(|byte| match byte {
                            Value::U8(byte) => Some(*byte),
                            _ => None,
                        })
                        .collect::<Option<Vec<u8>>>()?;
                    Some((*width, *height, bytes))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn unwrap_variant<'a>(value: &'a Value<'a>) -> &'a Value<'a> {
    match value {
        Value::Value(inner) => unwrap_variant(inner),
        value => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_split_into_name_and_path() {
        assert_eq!(
            split_address(":1.42/StatusNotifierItem"),
            (":1.42".to_owned(), "/StatusNotifierItem".to_owned())
        );
        assert_eq!(
            split_address("org.kde.StatusNotifierItem-7-1"),
            ("org.kde.StatusNotifierItem-7-1".to_owned(), DEFAULT_ITEM_PATH.to_owned())
        );
        assert_eq!(
            split_address(":1.9/org/ayatana/NotificationItem/app"),
            (":1.9".to_owned(), "/org/ayatana/NotificationItem/app".to_owned())
        );
    }

    #[test]
    fn icon_pixmaps_are_read_from_variants() {
        let raw: Vec<(i32, i32, Vec<u8>)> = vec![(1, 1, vec![255, 1, 2, 3])];
        let value = OwnedValue::try_from(Value::from(raw.clone())).unwrap();
        let properties = HashMap::from([("IconPixmap".to_owned(), value)]);
        assert_eq!(pixmaps(&properties, "IconPixmap"), raw);
        assert!(pixmaps(&properties, "AttentionIconPixmap").is_empty());
    }
}
