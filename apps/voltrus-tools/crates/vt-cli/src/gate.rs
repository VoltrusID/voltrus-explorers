//! Who may use the command-line tool and the MCP server.
//!
//! Both are a Pro feature ([`Feature::Cli`]): the trial, Pro, Team seats, the
//! fallback licence and the legacy unlock allow them; Community does not.
//! Source builds allow everything, as the app does.
//!
//! [`COMMUNITY_TASTE`] is the one switch for a free taste: when on,
//! Community may also *read* the free protocols' devices (Modbus, MQTT and
//! OPC UA clients) and list saved connections from the command line, but not
//! write, scan, simulate or run the MCP server.
//!
//! `voltrus demo` ([`Use::Demo`]) is free in every licence, as the app's
//! "Try demo" is: it runs the demo's simulators on 127.0.0.1 and reads only
//! them, so it shows Community what Tools does without touching a device.
//!
//! `voltrus opcua inventory` ([`Use::Inventory`]) is free in every licence
//! too. It only browses and reads an OPC UA server, which Community's OPC UA
//! client does in the app, and it is made for a PC inside a plant network
//! that runs the portable zip or AppImage with nothing installed and often no
//! internet: such a PC can't start the trial or sign in to Pro, so a Pro gate
//! would stop the very job the command exists for.

use vt_protocol::Protocol;
use vt_store::{Feature, Licence};

/// Off: the command-line tool and MCP server are Pro only.
pub const COMMUNITY_TASTE: bool = false;

/// What a command is about to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Read a device of this protocol (or browse it).
    Read(Protocol),
    /// List the saved connections or templates.
    List,
    /// Write to a device.
    Write,
    /// Scan the network.
    Scan,
    /// Run a simulator.
    Simulate,
    /// Serve MCP to an AI agent.
    Mcp,
    /// Run the demo: its own simulators on loopback, and clients of them.
    Demo,
    /// Export an OPC UA server's address-space inventory (browse and read only).
    Inventory,
    /// Read a drawing's PLC I/O list from files (no device).
    Drawings,
    /// Compare a drawing's I/O list with a PLC tag table.
    Drift,
}

/// Why a command was refused, for the person at the terminal.
pub fn check(licence: Licence, wanted: Use) -> Result<(), String> {
    check_with(licence, wanted, COMMUNITY_TASTE)
}

pub fn check_with(licence: Licence, wanted: Use, taste: bool) -> Result<(), String> {
    if matches!(wanted, Use::Demo | Use::Inventory | Use::Drawings)
        || (licence.allows(Feature::Cli)
            && (wanted != Use::Drift || licence.allows(Feature::DrawingDrift)))
    {
        return Ok(());
    }
    if taste {
        match wanted {
            Use::Read(Protocol::Modbus | Protocol::Mqtt | Protocol::Opcua) | Use::List => {
                return Ok(());
            }
            _ => {}
        }
    }
    Err(refusal(licence))
}

fn refusal(licence: Licence) -> String {
    let why = match licence {
        Licence::NotStarted => "Community doesn't include it",
        Licence::Expired => "the trial has ended",
        _ => "this licence doesn't include it",
    };
    format!(
        "The voltrus command-line tool and MCP server are part of Voltrus Tools Pro, and {why}. \
         Start the 14-day trial or subscribe in Voltrus Tools (Voltrus Tools ▸ Voltrus Tools Pro…), \
         or see {}. Run `voltrus licence` to see what this computer has.",
        vt_store::pricing::PLANS_URL
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_store::ProSource;

    const EVERY_USE: [Use; 8] = [
        Use::Read(Protocol::Modbus),
        Use::Read(Protocol::S7),
        Use::Read(Protocol::Opcua),
        Use::List,
        Use::Write,
        Use::Scan,
        Use::Simulate,
        Use::Mcp,
    ];

    #[test]
    fn pro_the_trial_and_source_builds_allow_everything() {
        let allowed = [
            Licence::Unrestricted,
            Licence::Trial {
                ends: 10,
                days_left: 1,
            },
            Licence::Unlocked,
            Licence::Pro {
                expires_at: None,
                source: ProSource::Console,
                grace: false,
            },
            Licence::Fallback { cutoff: 0 },
        ];
        for licence in allowed {
            for wanted in EVERY_USE {
                assert!(check(licence, wanted).is_ok(), "{licence:?} {wanted:?}");
            }
        }
    }

    #[test]
    fn community_is_refused_everything_with_a_way_to_upgrade() {
        for licence in [Licence::NotStarted, Licence::Expired] {
            for wanted in EVERY_USE {
                let refused = check_with(licence, wanted, false).unwrap_err();
                assert!(refused.contains("Voltrus Tools Pro"), "{refused}");
            }
        }
        assert!(
            check(Licence::Expired, Use::List)
                .unwrap_err()
                .contains("trial has ended")
        );
    }

    #[test]
    fn the_demo_is_free_everywhere() {
        for licence in [Licence::NotStarted, Licence::Expired, Licence::Unrestricted] {
            assert!(check_with(licence, Use::Demo, false).is_ok(), "{licence:?}");
        }
    }

    #[test]
    fn the_opcua_inventory_is_free_everywhere() {
        // A plant PC with the portable zip and no internet has never started the trial.
        for licence in [Licence::NotStarted, Licence::Expired, Licence::Unrestricted] {
            assert!(
                check_with(licence, Use::Inventory, false).is_ok(),
                "{licence:?}"
            );
        }
        // Reading or browsing the same server is still Pro.
        assert!(check_with(Licence::NotStarted, Use::Read(Protocol::Opcua), false).is_err());
    }

    #[test]
    fn the_community_taste_reads_free_protocols_only() {
        let community = Licence::Expired;
        assert!(check_with(community, Use::Read(Protocol::Modbus), true).is_ok());
        assert!(check_with(community, Use::Read(Protocol::Mqtt), true).is_ok());
        assert!(check_with(community, Use::Read(Protocol::Opcua), true).is_ok());
        assert!(check_with(community, Use::List, true).is_ok());
        for wanted in [
            Use::Read(Protocol::S7),
            Use::Write,
            Use::Scan,
            Use::Simulate,
            Use::Mcp,
        ] {
            assert!(check_with(community, wanted, true).is_err(), "{wanted:?}");
        }
    }
}
