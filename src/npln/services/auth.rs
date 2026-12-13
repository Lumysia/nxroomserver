use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use log::info;
use serde_json::json;
use tonic::{Request, Status};

use super::super::call::{Caller, last, user_id_of};
use super::super::proto::nn::npln::auth::v1::{
    self as pb, ExternalId, ExternalIdToken, ExternalIdType, User, UserExternalId,
    external_id_token, query_user_external_ids_request as query_ext,
    query_user_short_ids_request as query_short, query_user_short_ids_response as short,
};
use super::super::{Event, Npln, duration, timestamp, token, unix};
use super::{Reply, ok};

pub const TOKEN_LIFE: Duration = Duration::from_secs(8 * 60 * 60);

#[derive(Clone)]
pub struct Player {
    pub id: String,
    pub pid: u64,
    pub nsa: String,
    pub app: u64,
    pub created: SystemTime,
    pub last_login: SystemTime,
}

impl Player {
    pub fn short_id(&self) -> i64 {
        (self.pid % 9_000_000_000 + 1_000_000_000) as i64
    }
}

#[derive(Default)]
pub struct Users {
    pub by_id: BTreeMap<String, Player>,
}

impl Users {
    pub fn get(&self, id: &str) -> Option<&Player> {
        self.by_id.get(id)
    }

    pub fn same_player(&self, a: &str, b: &str) -> bool {
        a == b || matches!((self.get(a), self.get(b)), (Some(x), Some(y)) if x.pid == y.pid)
    }

    pub fn others(&self, id: &str) -> impl Iterator<Item = &Player> {
        self.by_id
            .values()
            .filter(move |p| !self.same_player(&p.id, id))
    }
}

pub fn user_id(pid: u64, kind: &str) -> String {
    let digest = aws_lc_rs::digest::digest(
        &aws_lc_rs::digest::SHA256,
        format!("npln-user:{kind}:{pid:016x}").as_bytes(),
    );
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut bits = 0u32;
    let mut have = 0;
    let mut out = String::from("u-");
    for byte in digest.as_ref() {
        bits = bits << 8 | *byte as u32;
        have += 8;
        while have >= 5 && out.len() < 22 {
            have -= 5;
            out.push(ALPHABET[(bits >> have & 31) as usize] as char);
        }
    }
    out
}

struct Identity {
    pid: u64,
    nsa: String,
    app: Option<u64>,
}

fn identity(external: Option<&ExternalIdToken>) -> Result<Identity, Status> {
    let token = match external.and_then(|t| t.token.as_ref()) {
        Some(external_id_token::Token::NsaIdToken(t)) => t,
        Some(external_id_token::Token::DummyExtIdToken(t)) => t,
        None => return Err(Status::invalid_argument("no external id token")),
    };
    let claims =
        token::claims(token).ok_or_else(|| Status::unauthenticated("id token unreadable"))?;
    let nsa = claims["sub"]
        .as_str()
        .ok_or_else(|| Status::unauthenticated("id token names no account"))?
        .to_string();
    let pid = crate::services::player_id("", Some(token))
        .ok_or_else(|| Status::unauthenticated("id token names no account"))?;
    let app = claims["nintendo"]["ai"]
        .as_str()
        .or(claims["ai"].as_str())
        .and_then(|a| u64::from_str_radix(a, 16).ok());
    Ok(Identity { pid, nsa, app })
}

impl Npln {
    fn sign_in(
        &self,
        caller_tenant: &str,
        external: Option<&ExternalIdToken>,
        kind: &str,
    ) -> Result<Player, Status> {
        let who = identity(external)?;
        let id = user_id(who.pid, kind);
        let now = super::super::now();
        let app = who.app.unwrap_or(self.room_title);
        let mut state = self.state();
        let fresh = !state.users.by_id.contains_key(&id);
        let player = state.users.by_id.entry(id.clone()).or_insert(Player {
            id: id.clone(),
            pid: who.pid,
            nsa: who.nsa.clone(),
            app,
            created: now,
            last_login: now,
        });
        player.last_login = now;
        player.app = app;
        let player = player.clone();
        drop(state);
        if fresh {
            info!("NPLN player {:#x} is {id} in {caller_tenant}", who.pid);
            self.emit(Event::Friends);
        }
        Ok(player)
    }

    pub fn access_token(&self, tenant: &str, player: &Player) -> pb::Token {
        let now = unix(super::super::now());
        let tid = tenant.trim_start_matches("tenants/");
        let access = self.signer.sign(
            Some("jwkSets/nplnAccessToken"),
            &json!({
                "iss": "npln", "sub": player.id, "iat": now, "exp": now + TOKEN_LIFE.as_secs() as i64,
                "npln": {
                    "aid": format!("a-{}", &player.id[2..]),
                    "app_id": format!("{:016x}", player.app),
                    "authorization": {"allow": ["**"], "deny": [], "nso_restricted": false},
                    "ext_id": player.nsa, "ext_id_type": ExternalIdType::NsaId as i32, "tid": tid,
                },
            }),
        );
        let refresh = self.signer.sign(
            None,
            &json!({"iss": "npln", "sub": player.id, "iat": now, "exp": now + 30 * 24 * 3600, "refresh": tid}),
        );
        pb::Token {
            user: format!("{tenant}/users/{}", player.id),
            access_token: access,
            refresh_token: refresh,
            ttl: Some(duration(TOKEN_LIFE)),
        }
    }

    fn refreshed(&self, tenant: &str, refresh: &str) -> Result<pb::Token, Status> {
        let claims = self
            .signer
            .verify(refresh, unix(super::super::now()))
            .filter(|c| c.get("refresh").is_some())
            .ok_or_else(|| Status::unauthenticated("refresh token not valid"))?;
        let id = claims["sub"].as_str().unwrap_or_default();
        let player = self
            .state()
            .users
            .get(id)
            .cloned()
            .ok_or_else(|| Status::not_found("user not found"))?;
        Ok(self.access_token(tenant, &player))
    }

    pub fn user_resource(&self, tenant: &str, player: &Player) -> User {
        User {
            name: format!("{tenant}/users/{}", player.id),
            account: format!("{tenant}/accounts/a-{}", &player.id[2..]),
            create_time: Some(timestamp(player.created)),
            last_login_time: Some(timestamp(player.last_login)),
            short_id: player.short_id(),
        }
    }
}

pub struct AuthService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::auth_server::Auth for AuthService {
    async fn create_user(&self, request: Request<pb::CreateUserRequest>) -> Reply<User> {
        let caller = Caller::of(&self.0, &request)?;
        let player = self.0.sign_in(
            &caller.tenant,
            request.get_ref().external_id_token.as_ref(),
            "user",
        )?;
        ok(self.0.user_resource(&caller.tenant, &player))
    }

    async fn issue_token(
        &self,
        request: Request<pb::IssueTokenRequest>,
    ) -> Reply<pb::IssueTokenResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let player = self.0.sign_in(
            &caller.tenant,
            request.get_ref().external_id_token.as_ref(),
            "user",
        )?;
        ok(pb::IssueTokenResponse {
            token: Some(self.0.access_token(&caller.tenant, &player)),
        })
    }

    async fn refresh_token(
        &self,
        request: Request<pb::RefreshTokenRequest>,
    ) -> Reply<pb::RefreshTokenResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let token = self
            .0
            .refreshed(&caller.tenant, &request.get_ref().refresh_token)?;
        ok(pb::RefreshTokenResponse { token: Some(token) })
    }

    async fn issue_prearranged_user_token(
        &self,
        request: Request<pb::IssuePrearrangedUserTokenRequest>,
    ) -> Reply<pb::IssuePrearrangedUserTokenResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.get_ref();
        let kind = format!("prearranged:{}", r.user_index);
        let player = self
            .0
            .sign_in(&caller.tenant, r.external_id_token.as_ref(), &kind)?;
        ok(pb::IssuePrearrangedUserTokenResponse {
            user: Some(self.0.user_resource(&caller.tenant, &player)),
            token: Some(self.0.access_token(&caller.tenant, &player)),
        })
    }

    async fn issue_anonymous_user_token(
        &self,
        request: Request<pb::IssueAnonymousUserTokenRequest>,
    ) -> Reply<pb::IssueAnonymousUserTokenResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let player = self.0.sign_in(
            &caller.tenant,
            request.get_ref().external_id_token.as_ref(),
            "anonymous",
        )?;
        ok(pb::IssueAnonymousUserTokenResponse {
            token: Some(self.0.access_token(&caller.tenant, &player)),
        })
    }

    async fn refresh_anonymous_user_token(
        &self,
        request: Request<pb::RefreshAnonymousTokenRequest>,
    ) -> Reply<pb::RefreshAnonymousTokenResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let token = self
            .0
            .refreshed(&caller.tenant, &request.get_ref().refresh_token)?;
        ok(pb::RefreshAnonymousTokenResponse { token: Some(token) })
    }

    async fn validate_token(&self, request: Request<()>) -> Reply<()> {
        Caller::of(&self.0, &request)?.user_id()?;
        ok(())
    }

    async fn list_users(
        &self,
        request: Request<pb::ListUsersRequest>,
    ) -> Reply<pb::ListUsersResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let state = self.0.state();
        let nsa = state
            .users
            .get(&me)
            .map(|p| p.nsa.clone())
            .unwrap_or_default();
        let users = state
            .users
            .by_id
            .values()
            .filter(|p| p.nsa == nsa)
            .map(|p| self.0.user_resource(&caller.tenant, p))
            .collect();
        ok(pb::ListUsersResponse { users })
    }

    async fn delete_user(&self, request: Request<pb::DeleteUserRequest>) -> Reply<()> {
        let caller = Caller::of(&self.0, &request)?;
        let me = caller.user_id()?.to_string();
        let target = user_id_of(&caller.resolve(&request.get_ref().name)).to_string();
        if target != me {
            return Err(Status::permission_denied(
                "only your own user can be deleted",
            ));
        }
        self.0.state().users.by_id.remove(&target);
        self.0.emit(Event::Friends);
        ok(())
    }
}

pub struct UserService(pub Arc<Npln>);

#[tonic::async_trait]
impl pb::user_service_server::UserService for UserService {
    async fn query_user_external_ids(
        &self,
        request: Request<pb::QueryUserExternalIdsRequest>,
    ) -> Reply<pb::QueryUserExternalIdsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let r = request.get_ref();
        let state = self.0.state();
        let external = |p: &Player| UserExternalId {
            name: format!("{}/users/{}/externalIds/nsa", caller.tenant, p.id),
            user: caller.user_name(&p.id),
            external_id: Some(ExternalId {
                r#type: ExternalIdType::NsaId as i32,
                id: p.nsa.clone(),
            }),
            token_last_issue_time: Some(timestamp(p.last_login)),
        };
        let found: Vec<UserExternalId> = match &r.condition {
            Some(query_ext::Condition::ExternalIdCondition(c)) => c
                .users
                .iter()
                .filter_map(|u| state.users.get(user_id_of(&caller.resolve(u))))
                .map(external)
                .collect(),
            Some(query_ext::Condition::UserCondition(c)) => state
                .users
                .by_id
                .values()
                .filter(|p| {
                    c.external_ids
                        .iter()
                        .any(|e| e.id.eq_ignore_ascii_case(&p.nsa))
                })
                .map(external)
                .collect(),
            None => Vec::new(),
        };
        let (user_external_ids, next_page_token) =
            super::super::call::page(&found, r.page_size, &r.page_token);
        ok(pb::QueryUserExternalIdsResponse {
            user_external_ids,
            next_page_token,
        })
    }

    async fn get_user(&self, request: Request<pb::GetUserRequest>) -> Reply<User> {
        let caller = Caller::of(&self.0, &request)?;
        let id = user_id_of(&caller.resolve(&request.get_ref().name)).to_string();
        let state = self.0.state();
        let player = state
            .users
            .get(&id)
            .ok_or_else(|| Status::not_found("user not found"))?;
        ok(self.0.user_resource(&caller.tenant, player))
    }

    async fn query_user_short_ids(
        &self,
        request: Request<pb::QueryUserShortIdsRequest>,
    ) -> Reply<pb::QueryUserShortIdsResponse> {
        let caller = Caller::of(&self.0, &request)?;
        let state = self.0.state();
        let pair = |p: &Player| short::UserShortId {
            user_id: p.id.clone(),
            short_id: p.short_id(),
        };
        let user_short_ids = match &request.get_ref().condition {
            Some(query_short::Condition::UserIds(ids)) => ids
                .ids
                .iter()
                .filter_map(|u| state.users.get(last(&caller.resolve(u))))
                .map(pair)
                .collect(),
            Some(query_short::Condition::ShortIds(ids)) => state
                .users
                .by_id
                .values()
                .filter(|p| ids.ids.contains(&p.short_id()))
                .map(pair)
                .collect(),
            None => Vec::new(),
        };
        ok(pb::QueryUserShortIdsResponse { user_short_ids })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_ids_have_nintendos_shape() {
        let id = user_id(0x1234, "user");
        assert_eq!(id.len(), 22);
        assert!(id.starts_with("u-"));
        assert_eq!(id, user_id(0x1234, "user"));
        assert_ne!(id, user_id(0x1234, "anonymous"));
    }
}
