//! Event-driven Bluetooth Low Energy (BLE) AirDrop integration over BlueZ D-Bus.
//!
//! Two capabilities (both 100% unprivileged over system D-Bus):
//! 1. **BLE Wake-up Advertiser** (`BleWakeAdvertiser`): broadcasts Apple's AirDrop
//!    BLE advertisement (`0x004c`, type `0x05`) via `org.bluez.LEAdvertisingManager1`
//!    so nearby idle iPhones wake their AWDL radio when AirBridge sends files.
//! 2. **Passive Event-Driven BLE Scanner** (`start_ble_airdrop_watcher`): subscribes
//!    to BlueZ D-Bus signals (`InterfacesAdded` / `PropertiesChanged`) with zero
//!    polling, firing whenever an iPhone nearby opens Share -> AirDrop.

use futures_util::StreamExt;
use owly_airdrop::proto::ble::{APPLE_COMPANY_ID, Advert, INTERVAL_MS};
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use zbus::MatchRule;
use zbus::message::Type as MessageType;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const BLUEZ: &str = "org.bluez";
const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
const ADV_MANAGER_IFACE: &str = "org.bluez.LEAdvertisingManager1";
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";

static NEXT_ADV_ID: AtomicU32 = AtomicU32::new(1);

/// An AirDrop BLE advertisement observed from a nearby Apple device.
#[derive(Debug, Clone)]
pub struct ObservedBleAdvert {
    pub seen_at: Instant,
    /// Four 2-byte contact-hash prefixes (hex) carried in Apple's AirDrop BLE payload.
    pub contact_hashes: BTreeSet<String>,
}

/// Parses an Apple manufacturer-specific BLE payload (`0x004c`) for the AirDrop
/// TLV (type `0x05`, length `0x12`), returning its non-zero contact hashes.
/// Adapted from Samara (`TurcanS/samara`).
pub fn parse_apple_airdrop_tlv(payload: &[u8]) -> Option<BTreeSet<String>> {
    let mut i = 0;
    while i + 2 <= payload.len() {
        let kind = payload[i];
        let len = payload[i + 1] as usize;
        let body = payload.get(i + 2..i + 2 + len)?;
        if kind == 0x05 && len == 0x12 {
            let mut hashes = BTreeSet::new();
            for j in (9..17).step_by(2) {
                hashes.insert(format!("{:02x}{:02x}", body[j], body[j + 1]));
            }
            // Ignore all-zero wake-up advertisements (non-Apple senders like ourselves).
            if hashes.len() > 1 || !hashes.contains("0000") {
                return Some(hashes);
            }
            return None;
        }
        i += 2 + len;
    }
    None
}

/// Selects a BlueZ adapter path (matching `preferred` like `"hci0"` if given).
async fn find_bluez_adapter(
    conn: &zbus::Connection,
    preferred: Option<&str>,
    require_adv_manager: bool,
) -> io::Result<OwnedObjectPath> {
    let objects = zbus::fdo::ObjectManagerProxy::builder(conn)
        .destination(BLUEZ)
        .and_then(|b| b.path("/"))
        .map_err(io::Error::other)?
        .build()
        .await
        .map_err(io::Error::other)?
        .get_managed_objects()
        .await
        .map_err(io::Error::other)?;

    let mut adapters: Vec<OwnedObjectPath> = objects
        .into_iter()
        .filter(|(_, ifaces)| {
            if require_adv_manager {
                ifaces.keys().any(|k| k.as_str() == ADV_MANAGER_IFACE)
            } else {
                ifaces.keys().any(|k| k.as_str() == ADAPTER_IFACE)
            }
        })
        .map(|(path, _)| path)
        .collect();
    adapters.sort_by(|a, b| a.as_str().cmp(b.as_str()));

    if let Some(pref) = preferred
        && let Some(found) = adapters
            .iter()
            .find(|p| p.as_str().ends_with(&format!("/{pref}")))
    {
        return Ok(found.clone());
    }

    adapters.into_iter().next().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no compatible BlueZ Bluetooth LE adapter found",
        )
    })
}

/// D-Bus `org.bluez.LEAdvertisement1` object registered with BlueZ to wake nearby iPhones.
struct AirDropLeAdvertisement {
    data: Vec<u8>,
}

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl AirDropLeAdvertisement {
    fn release(&self) {
        tracing::debug!("BlueZ released AirBridge BLE wake advertisement");
    }

    #[zbus(property, name = "Type")]
    fn kind(&self) -> &str {
        "peripheral"
    }

    #[zbus(property)]
    fn min_interval(&self) -> u32 {
        INTERVAL_MS
    }

    #[zbus(property)]
    fn max_interval(&self) -> u32 {
        INTERVAL_MS
    }

    #[zbus(property)]
    fn manufacturer_data(&self) -> HashMap<u16, Value<'_>> {
        HashMap::from([(APPLE_COMPANY_ID, Value::from(self.data.clone()))])
    }
}

/// Active BlueZ BLE wake-up advertisement. Automatically unregisters when stopped or dropped.
pub struct BleWakeRegistration {
    conn: zbus::Connection,
    adapter: OwnedObjectPath,
    path: OwnedObjectPath,
}

impl BleWakeRegistration {
    /// Registers an AirDrop BLE wake-up advertisement on the selected (or default) Bluetooth adapter.
    pub async fn start(preferred_adapter: Option<&str>) -> io::Result<Self> {
        let conn = zbus::Connection::system().await.map_err(io::Error::other)?;
        let adapter = find_bluez_adapter(&conn, preferred_adapter, true).await?;

        // Ensure adapter is powered on (without forcing anything if already powered).
        let _ = conn
            .call_method(
                Some(BLUEZ),
                adapter.as_str(),
                Some(PROPERTIES_IFACE),
                "Set",
                &(ADAPTER_IFACE, "Powered", Value::from(true)),
            )
            .await;

        let n = NEXT_ADV_ID.fetch_add(1, Ordering::Relaxed);
        let path: OwnedObjectPath =
            ObjectPath::try_from(format!("/org/airbridge/advert_{}_{n}", std::process::id()))
                .map_err(io::Error::other)?
                .into();

        let tag: [u8; 3] = rand::random();
        let advert = Advert::anonymous(tag);
        conn.object_server()
            .at(
                &path,
                AirDropLeAdvertisement {
                    data: advert.manufacturer_data(),
                },
            )
            .await
            .map_err(io::Error::other)?;

        let options = HashMap::<&str, Value>::new();
        if let Err(e) = conn
            .call_method(
                Some(BLUEZ),
                adapter.as_str(),
                Some(ADV_MANAGER_IFACE),
                "RegisterAdvertisement",
                &(&path, options),
            )
            .await
        {
            let _ = conn
                .object_server()
                .remove::<AirDropLeAdvertisement, _>(&path)
                .await;
            return Err(io::Error::other(format!(
                "BlueZ RegisterAdvertisement failed: {e}"
            )));
        }

        tracing::info!(adapter = %adapter, "BLE AirDrop wake advertisement active");
        Ok(Self {
            conn,
            adapter,
            path,
        })
    }

    pub async fn stop(self) {
        let _ = self
            .conn
            .call_method(
                Some(BLUEZ),
                self.adapter.as_str(),
                Some(ADV_MANAGER_IFACE),
                "UnregisterAdvertisement",
                &(&self.path,),
            )
            .await;
        let _ = self
            .conn
            .object_server()
            .remove::<AirDropLeAdvertisement, _>(&self.path)
            .await;
        tracing::debug!("BLE AirDrop wake advertisement unregistered");
    }
}

fn extract_apple_manufacturer_data(props: &HashMap<String, OwnedValue>) -> Option<Vec<u8>> {
    let md: HashMap<u16, OwnedValue> = props
        .get("ManufacturerData")?
        .try_clone()
        .ok()?
        .try_into()
        .ok()?;
    md.get(&APPLE_COMPANY_ID)?.try_clone().ok()?.try_into().ok()
}

/// Handle to an active event-driven BLE watcher task. Stopping drops the BlueZ
/// D-Bus connection so BlueZ immediately stops LE scanning.
pub struct BleWatcherHandle {
    task: JoinHandle<()>,
}

impl BleWatcherHandle {
    pub fn stop(self) {
        self.task.abort();
    }
}

/// Starts an event-driven, zero-polling BlueZ BLE listener that emits an event
/// whenever a nearby iPhone opens Share -> AirDrop.
pub async fn start_ble_airdrop_watcher(
    preferred_adapter: Option<String>,
) -> io::Result<(BleWatcherHandle, mpsc::Receiver<ObservedBleAdvert>)> {
    let conn = zbus::Connection::system().await.map_err(io::Error::other)?;
    let adapter = find_bluez_adapter(&conn, preferred_adapter.as_deref(), false).await?;

    let filter: HashMap<&str, Value<'_>> = HashMap::from([
        ("Transport", Value::from("le")),
        ("DuplicateData", Value::from(true)),
    ]);
    conn.call_method(
        Some(BLUEZ),
        adapter.as_str(),
        Some(ADAPTER_IFACE),
        "SetDiscoveryFilter",
        &(filter,),
    )
    .await
    .map_err(io::Error::other)?;

    let props_rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(BLUEZ)
        .map_err(io::Error::other)?
        .interface(PROPERTIES_IFACE)
        .map_err(io::Error::other)?
        .member("PropertiesChanged")
        .map_err(io::Error::other)?
        .add_arg("org.bluez.Device1")
        .map_err(io::Error::other)?
        .build();

    let added_rule = MatchRule::builder()
        .msg_type(MessageType::Signal)
        .sender(BLUEZ)
        .map_err(io::Error::other)?
        .interface("org.freedesktop.DBus.ObjectManager")
        .map_err(io::Error::other)?
        .member("InterfacesAdded")
        .map_err(io::Error::other)?
        .build();

    let mut props_stream = zbus::MessageStream::for_match_rule(props_rule, &conn, Some(128))
        .await
        .map_err(io::Error::other)?;
    let mut added_stream = zbus::MessageStream::for_match_rule(added_rule, &conn, Some(128))
        .await
        .map_err(io::Error::other)?;

    conn.call_method(
        Some(BLUEZ),
        adapter.as_str(),
        Some(ADAPTER_IFACE),
        "StartDiscovery",
        &(),
    )
    .await
    .map_err(io::Error::other)?;

    let (tx, rx) = mpsc::channel(64);
    let task = tokio::spawn(async move {
        let _conn_keepalive = conn;
        let _adapter_keepalive = adapter;
        loop {
            tokio::select! {
                Some(Ok(msg)) = props_stream.next() => {
                    if let Ok((_, props, _)) = msg.body().deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                        && let Some(data) = extract_apple_manufacturer_data(&props)
                        && let Some(hashes) = parse_apple_airdrop_tlv(&data)
                        && tx
                            .send(ObservedBleAdvert {
                                seen_at: Instant::now(),
                                contact_hashes: hashes,
                            })
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
                Some(Ok(msg)) = added_stream.next() => {
                    if let Ok((_, ifaces)) = msg.body().deserialize::<(OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>)>()
                        && let Some(dev_props) = ifaces.get("org.bluez.Device1")
                        && let Some(data) = extract_apple_manufacturer_data(dev_props)
                        && let Some(hashes) = parse_apple_airdrop_tlv(&data)
                        && tx
                            .send(ObservedBleAdvert {
                                seen_at: Instant::now(),
                                contact_hashes: hashes,
                            })
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
                else => break,
            }
        }
    });

    Ok((BleWatcherHandle { task }, rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_apple_airdrop_ble_payload() {
        // Apple TLV: type 0x05, len 0x12 (18 bytes), 9 header bytes, 4x2 contact hashes, 1 trailer
        let mut payload = vec![0x05, 0x12, 0x40, 0x11, 0x22, 0x33, 0, 0, 0, 0, 0x03];
        payload.extend([0xab, 0xcd, 0x12, 0x34, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let hashes = parse_apple_airdrop_tlv(&payload).unwrap();
        assert!(hashes.contains("abcd"));
        assert!(hashes.contains("1234"));
    }

    #[test]
    fn ignores_all_zero_wake_advert() {
        let mut payload = vec![0x05, 0x12];
        payload.extend([0u8; 18]);
        assert!(parse_apple_airdrop_tlv(&payload).is_none());
    }
}
