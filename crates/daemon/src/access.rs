//! Who may talk to the daemon. Decided per connection from SO_PEERCRED:
//! root; a user with an active, local session on a seat (logind); optionally members of a group.

use std::sync::Mutex;

/// A logind session, reduced to what the decision needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub uid: u32,
    pub active: bool,
    pub remote: bool,
    pub seat: Option<String>,
}

/// Why a peer was let in (logged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowed {
    Root,
    Group,
    LocalSession,
}

/// Pure decision. `sessions` is the result of asking logind for the peer's sessions (only
/// consulted for non-root, non-group peers).
pub fn decide(
    uid: u32,
    in_group: bool,
    sessions: impl FnOnce() -> Result<Vec<Session>, String>,
) -> Result<Allowed, String> {
    if uid == 0 {
        return Ok(Allowed::Root);
    }
    if in_group {
        return Ok(Allowed::Group);
    }
    match sessions() {
        Ok(list) => {
            let local = list.iter().any(|s| s.uid == uid && s.active && !s.remote && s.seat.is_some());
            if local {
                Ok(Allowed::LocalSession)
            } else {
                Err("access denied: no active local session on a seat (remote and inactive sessions are not allowed)"
                    .into())
            }
        }
        Err(e) => Err(format!("access denied: cannot ask logind about your sessions ({e})")),
    }
}

pub struct Access {
    group: Option<String>,
    conn: Mutex<Option<zbus::blocking::Connection>>,
}

impl Access {
    pub fn new(group: Option<String>) -> Self {
        Self { group, conn: Mutex::new(None) }
    }

    pub fn check(&self, uid: u32) -> Result<Allowed, String> {
        decide(uid, self.in_group(uid), || self.logind_sessions(uid))
    }

    fn in_group(&self, uid: u32) -> bool {
        let Some(name) = &self.group else { return false };
        let (Ok(Some(user)), Ok(Some(group))) =
            (nix::unistd::User::from_uid(uid.into()), nix::unistd::Group::from_name(name))
        else {
            return false;
        };
        user.gid == group.gid || group.mem.contains(&user.name)
    }

    fn logind_sessions(&self, uid: u32) -> Result<Vec<Session>, String> {
        let mut slot = self.conn.lock().map_err(|_| "poisoned")?;
        let result = Self::query(slot.get_or_insert_with_conn()?, uid);
        if result.is_err() {
            *slot = None; // reconnect next time
        }
        result
    }

    fn query(conn: &zbus::blocking::Connection, uid: u32) -> Result<Vec<Session>, String> {
        const DEST: &str = "org.freedesktop.login1";
        let e = |e: zbus::Error| e.to_string();
        let reply = conn
            .call_method(
                Some(DEST),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "ListSessions",
                &(),
            )
            .map_err(e)?;
        let listed: Vec<(String, u32, String, String, zbus::zvariant::OwnedObjectPath)> =
            reply.body().deserialize().map_err(|x| x.to_string())?;
        let mut out = Vec::new();
        for (_id, suid, _user, seat, path) in listed.into_iter().filter(|s| s.1 == uid) {
            let get = |prop: &str| -> Result<bool, String> {
                let r = conn
                    .call_method(
                        Some(DEST),
                        path.as_str(),
                        Some("org.freedesktop.DBus.Properties"),
                        "Get",
                        &("org.freedesktop.login1.Session", prop),
                    )
                    .map_err(e)?;
                let v: zbus::zvariant::OwnedValue = r.body().deserialize().map_err(|x| x.to_string())?;
                bool::try_from(v).map_err(|x| x.to_string())
            };
            out.push(Session {
                uid: suid,
                active: get("Active")?,
                remote: get("Remote")?,
                seat: (!seat.is_empty()).then_some(seat),
            });
        }
        Ok(out)
    }
}

trait ConnSlot {
    fn get_or_insert_with_conn(&mut self) -> Result<&zbus::blocking::Connection, String>;
}

impl ConnSlot for Option<zbus::blocking::Connection> {
    fn get_or_insert_with_conn(&mut self) -> Result<&zbus::blocking::Connection, String> {
        if self.is_none() {
            *self = Some(zbus::blocking::Connection::system().map_err(|e| e.to_string())?);
        }
        Ok(self.as_ref().expect("just set"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(uid: u32, active: bool, remote: bool, seat: Option<&str>) -> Session {
        Session { uid, active, remote, seat: seat.map(Into::into) }
    }

    fn never() -> Result<Vec<Session>, String> {
        panic!("logind must not be asked")
    }

    #[test]
    fn root_needs_no_session() {
        assert_eq!(decide(0, false, never), Ok(Allowed::Root));
    }

    #[test]
    fn local_active_seat_session_is_allowed() {
        assert_eq!(decide(1000, false, || Ok(vec![s(1000, true, false, Some("seat0"))])), Ok(Allowed::LocalSession));
    }

    /// An ssh login of the same user must not reach the controller: the rule is about
    /// physical presence, not about being a user.
    #[test]
    fn remote_session_is_rejected() {
        let r = decide(1000, false, || Ok(vec![s(1000, true, true, None)]));
        assert!(r.unwrap_err().contains("no active local session"));
    }

    #[test]
    fn inactive_or_seatless_or_foreign_sessions_are_rejected() {
        for list in [
            vec![s(1000, false, false, Some("seat0"))],
            vec![s(1000, true, false, None)],
            vec![s(1001, true, false, Some("seat0"))],
            vec![],
        ] {
            assert!(decide(1000, false, || Ok(list.clone())).is_err(), "{list:?}");
        }
    }

    #[test]
    fn group_member_skips_logind() {
        assert_eq!(decide(1000, true, never), Ok(Allowed::Group));
    }

    #[test]
    fn logind_failure_denies_with_reason() {
        let e = decide(1000, false, || Err("no bus".into())).unwrap_err();
        assert!(e.contains("logind") && e.contains("no bus"));
    }
}
