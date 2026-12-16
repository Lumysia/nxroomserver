use super::{
    Held, Invited, change_host, change_owner, host_urls, join, leave, unregister, urls_of,
};
use crate::nex::proto::matchmaking::{
    DeletionEntry, GatheringStats, GatheringURLs, Invitation, ParticipantDetails, match_making,
    match_making_ext,
};
use crate::nex::result;
use crate::nex::wire::{AnyData, ResultRange};
use crate::services::Call;
use crate::services::notify::event;

const POLICY_INVITE_ONLY: u32 = 96;

impl Call<'_> {
    fn find(&self, range: &ResultRange, keep: impl Fn(&Held) -> bool) -> Vec<AnyData> {
        let gatherings = &self.state.gatherings;
        let found: Vec<&Held> = gatherings.store.values().filter(|g| keep(g)).collect();
        range
            .apply(found)
            .into_iter()
            .map(|g| gatherings.any(g))
            .collect()
    }

    fn remove(&mut self, gid: u32, reason: u32) -> Result<(), u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        let entries: Vec<DeletionEntry> = g
            .participants
            .iter()
            .filter(|p| **p != self.me)
            .map(|pid| DeletionEntry {
                revision: 0,
                gid,
                pid: *pid,
                reason,
            })
            .collect();
        self.state.gatherings.deletions.extend(entries);
        unregister(self.state, gid, self.me);
        Ok(())
    }

    fn details(&self, gid: u32) -> Result<Vec<ParticipantDetails>, u32> {
        Ok(self
            .state
            .gatherings
            .get(gid)?
            .participants
            .iter()
            .map(|pid| ParticipantDetails {
                revision: 0,
                pid: *pid,
                name: self.state.account_of(*pid).unwrap_or(*pid).to_string(),
                message: String::new(),
                participants: 1,
            })
            .collect())
    }

    fn participant_urls(&self, gid: u32) -> Result<Vec<String>, u32> {
        let g = self.state.gatherings.get(gid)?;
        Ok(g.participants
            .iter()
            .flat_map(|pid| urls_of(self.state, *pid))
            .collect())
    }

    fn migrate(&mut self, gid: u32, candidates: &[u64]) -> Result<(), u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        let previous = g.base.owner;
        let next = candidates
            .iter()
            .copied()
            .find(|p| g.participants.contains(p))
            .or_else(|| g.participants.iter().copied().find(|p| *p != previous));
        if let Some(next) = next {
            change_owner(self.state, gid, previous, next);
        }
        Ok(())
    }

    fn take_host(&mut self, gid: u32, claim_ownership: bool) -> Result<(), u32> {
        let previous = self.state.gatherings.member_mut(gid, self.me)?.base.owner;
        change_host(self.state, gid, self.me, self.me);
        if claim_ownership && previous != self.me {
            change_owner(self.state, gid, previous, self.me);
        }
        Ok(())
    }

    fn answer_invitation(&mut self, gid: u32) -> Result<(), u32> {
        let g = self
            .state
            .gatherings
            .store
            .get_mut(&gid)
            .ok_or(result::SESSION_VOID)?;
        let before = g.invited.len();
        g.invited.retain(|i| i.guest != self.me);
        if g.invited.len() == before {
            return Err(result::NOT_PARTICIPATED);
        }
        Ok(())
    }
}

impl match_making::Handler for Call<'_> {
    fn register_gathering(&mut self, gathering: AnyData) -> Result<u32, u32> {
        Ok(self
            .state
            .gatherings
            .register(Held::of(&gathering)?, self.me))
    }

    fn unregister_gathering(&mut self, gid: u32) -> Result<bool, u32> {
        self.state.gatherings.member_mut(gid, self.me)?;
        unregister(self.state, gid, self.me);
        Ok(true)
    }

    fn unregister_gatherings(&mut self, gids: Vec<u32>) -> Result<bool, u32> {
        for gid in gids {
            if self.state.gatherings.member_mut(gid, self.me).is_ok() {
                unregister(self.state, gid, self.me);
            }
        }
        Ok(true)
    }

    fn update_gathering(&mut self, gathering: AnyData) -> Result<bool, u32> {
        let updated = Held::of(&gathering)?;
        let g = self.state.gatherings.member_mut(updated.base.id, self.me)?;
        let (owner, host) = (g.base.owner, g.base.host);
        g.base = updated.base;
        g.base.owner = owner;
        g.base.host = host;
        Ok(true)
    }

    fn invite(&mut self, gid: u32, pids: Vec<u64>, message: String) -> Result<bool, u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        for guest in &pids {
            g.invited.retain(|i| i.guest != *guest);
            g.invited.push(Invited {
                guest: *guest,
                message: message.clone(),
            });
        }
        Ok(true)
    }

    fn accept_invitation(&mut self, gid: u32, message: String) -> Result<bool, u32> {
        self.answer_invitation(gid)?;
        join(self.state, gid, self.me, &[], &message)?;
        Ok(true)
    }

    fn decline_invitation(&mut self, gid: u32, _message: String) -> Result<bool, u32> {
        self.answer_invitation(gid)?;
        Ok(true)
    }

    fn cancel_invitation(
        &mut self,
        gid: u32,
        pids: Vec<u64>,
        _message: String,
    ) -> Result<bool, u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        g.invited.retain(|i| !pids.contains(&i.guest));
        Ok(true)
    }

    fn get_invitations_sent(&mut self, gid: u32) -> Result<Vec<Invitation>, u32> {
        Ok(self
            .state
            .gatherings
            .get(gid)?
            .invited
            .iter()
            .map(|i| Invitation {
                revision: 0,
                gid,
                guest: i.guest as u32,
                message: i.message.clone(),
            })
            .collect())
    }

    fn get_invitations_received(&mut self) -> Result<Vec<Invitation>, u32> {
        Ok(self
            .state
            .gatherings
            .store
            .values()
            .flat_map(|g| {
                g.invited
                    .iter()
                    .filter(|i| i.guest == self.me)
                    .map(|i| Invitation {
                        revision: 0,
                        gid: g.base.id,
                        guest: i.guest as u32,
                        message: i.message.clone(),
                    })
            })
            .collect())
    }

    fn participate(&mut self, gid: u32, message: String) -> Result<bool, u32> {
        let g = self.state.gatherings.get(gid)?;
        let invited = g.invited.iter().any(|i| i.guest == self.me);
        if g.base.participation_policy == POLICY_INVITE_ONLY && !invited && g.base.owner != self.me
        {
            return Err(result::ACCESS_DENIED);
        }
        join(self.state, gid, self.me, &[], &message)?;
        Ok(true)
    }

    fn cancel_participation(&mut self, gid: u32, message: String) -> Result<bool, u32> {
        self.state.gatherings.get(gid)?;
        leave(
            self.state,
            gid,
            self.me,
            event::CANCEL_PARTICIPATION,
            &message,
        );
        Ok(true)
    }

    fn get_participants(&mut self, gid: u32) -> Result<Vec<u64>, u32> {
        Ok(self.state.gatherings.get(gid)?.participants.clone())
    }

    fn add_participants(&mut self, gid: u32, pids: Vec<u64>, message: String) -> Result<bool, u32> {
        self.state.gatherings.member_mut(gid, self.me)?;
        join(self.state, gid, self.me, &pids, &message)?;
        Ok(true)
    }

    fn get_detailed_participants(&mut self, gid: u32) -> Result<Vec<ParticipantDetails>, u32> {
        self.details(gid)
    }

    fn get_participants_urls(&mut self, gid: u32) -> Result<Vec<String>, u32> {
        self.participant_urls(gid)
    }

    fn find_by_type(&mut self, kind: String, range: ResultRange) -> Result<Vec<AnyData>, u32> {
        Ok(self.find(&range, |g| self.state.gatherings.any(g).name == kind))
    }

    fn find_by_description(
        &mut self,
        description: String,
        range: ResultRange,
    ) -> Result<Vec<AnyData>, u32> {
        Ok(self.find(&range, |g| g.base.description == description))
    }

    fn find_by_id(&mut self, ids: Vec<u32>) -> Result<Vec<AnyData>, u32> {
        Ok(self.find(
            &ResultRange {
                size: 0,
                ..Default::default()
            },
            |g| ids.contains(&g.base.id),
        ))
    }

    fn find_by_single_id(&mut self, gid: u32) -> Result<(bool, AnyData), u32> {
        let gatherings = &self.state.gatherings;
        Ok(match gatherings.store.get(&gid) {
            Some(g) => (true, gatherings.any(g)),
            None => (
                false,
                AnyData::of(&Default::default() as &crate::nex::proto::matchmaking::Gathering),
            ),
        })
    }

    fn find_by_owner(&mut self, owner: u64, range: ResultRange) -> Result<Vec<AnyData>, u32> {
        Ok(self.find(&range, |g| g.base.owner == owner))
    }

    fn find_by_participants(&mut self, pids: Vec<u64>) -> Result<Vec<AnyData>, u32> {
        Ok(self.find(
            &ResultRange {
                size: 0,
                ..Default::default()
            },
            |g| g.participants.iter().any(|p| pids.contains(p)),
        ))
    }

    fn find_invitations(&mut self, range: ResultRange) -> Result<Vec<AnyData>, u32> {
        Ok(self.find(&range, |g| g.invited.iter().any(|i| i.guest == self.me)))
    }

    fn launch_session(&mut self, gid: u32, url: String) -> Result<bool, u32> {
        self.update_session_url(gid, url)
    }

    fn update_session_url(&mut self, gid: u32, url: String) -> Result<bool, u32> {
        self.state.gatherings.member_mut(gid, self.me)?.urls = vec![url];
        Ok(true)
    }

    fn get_session_url(&mut self, gid: u32) -> Result<(bool, String), u32> {
        let url = host_urls(self.state, gid)?.into_iter().next();
        Ok((url.is_some(), url.unwrap_or_default()))
    }

    fn get_state(&mut self, gid: u32) -> Result<(bool, u32), u32> {
        Ok((true, self.state.gatherings.get(gid)?.base.state))
    }

    fn set_state(&mut self, gid: u32, state: u32) -> Result<bool, u32> {
        self.state.gatherings.member_mut(gid, self.me)?.base.state = state;
        Ok(true)
    }

    fn report_stats(&mut self, gid: u32, stats: Vec<GatheringStats>) -> Result<bool, u32> {
        let g = self.state.gatherings.member_mut(gid, self.me)?;
        for s in stats {
            g.stats.insert(s.pid, (s.flags, s.values));
        }
        Ok(true)
    }

    fn get_stats(
        &mut self,
        gid: u32,
        pids: Vec<u64>,
        columns: Vec<u8>,
    ) -> Result<(bool, Vec<GatheringStats>), u32> {
        let g = self.state.gatherings.get(gid)?;
        let stats = pids
            .iter()
            .filter_map(|pid| {
                let (flags, values) = g.stats.get(pid)?;
                let picked = if columns.is_empty() {
                    values.clone()
                } else {
                    columns
                        .iter()
                        .filter_map(|c| values.get(*c as usize).copied())
                        .collect()
                };
                Some(GatheringStats {
                    revision: 0,
                    pid: *pid,
                    flags: *flags,
                    values: picked,
                })
            })
            .collect();
        Ok((true, stats))
    }

    fn delete_gathering(&mut self, gid: u32) -> Result<bool, u32> {
        self.remove(gid, 0)?;
        Ok(true)
    }

    fn get_pending_deletions(
        &mut self,
        reason: u32,
        range: ResultRange,
    ) -> Result<(bool, Vec<DeletionEntry>), u32> {
        let mine: Vec<DeletionEntry> = self
            .state
            .gatherings
            .deletions
            .iter()
            .filter(|d| d.pid == self.me && d.reason == reason)
            .cloned()
            .collect();
        Ok((true, range.apply(mine)))
    }

    fn delete_from_deletions(&mut self, deletions: Vec<u32>) -> Result<bool, u32> {
        self.state
            .gatherings
            .deletions
            .retain(|d| d.pid != self.me || !deletions.contains(&d.gid));
        Ok(true)
    }

    fn migrate_gathering_ownership_v1(
        &mut self,
        gid: u32,
        potential_owners: Vec<u64>,
    ) -> Result<bool, u32> {
        self.migrate(gid, &potential_owners)?;
        Ok(true)
    }

    fn find_by_description_like(
        &mut self,
        description: String,
        range: ResultRange,
    ) -> Result<Vec<AnyData>, u32> {
        let wanted = description.trim_matches('%').to_lowercase();
        Ok(self.find(&range, |g| {
            g.base.description.to_lowercase().contains(&wanted)
        }))
    }

    fn register_local_url(&mut self, gid: u32, url: String) -> Result<(), u32> {
        self.register_local_urls(gid, vec![url])
    }

    fn register_local_urls(&mut self, gid: u32, urls: Vec<String>) -> Result<(), u32> {
        self.state.gatherings.member_mut(gid, self.me)?;
        if let Some(client) = self.state.clients.get_mut(&self.cid) {
            for url in urls {
                let url = crate::nex::types::StationUrl::parse(&url);
                if !client.urls.contains(&url) {
                    client.urls.push(url);
                }
            }
        }
        Ok(())
    }

    fn update_session_host_v1(&mut self, gid: u32) -> Result<(), u32> {
        self.take_host(gid, false)
    }

    fn get_session_urls(&mut self, gid: u32) -> Result<Vec<String>, u32> {
        host_urls(self.state, gid)
    }

    fn update_session_host(&mut self, gid: u32, is_migrate_owner: bool) -> Result<(), u32> {
        self.take_host(gid, is_migrate_owner)
    }

    fn update_gathering_ownership(
        &mut self,
        gid: u32,
        _participants_only: bool,
    ) -> Result<bool, u32> {
        let previous = self.state.gatherings.member_mut(gid, self.me)?.base.owner;
        if previous != self.me {
            change_owner(self.state, gid, previous, self.me);
        }
        Ok(true)
    }

    fn migrate_gathering_ownership(
        &mut self,
        gid: u32,
        potential_owners: Vec<u64>,
        _participants_only: bool,
    ) -> Result<(), u32> {
        self.migrate(gid, &potential_owners)
    }
}

impl match_making_ext::Handler for Call<'_> {
    fn end_participation(&mut self, gid: u32, message: String) -> Result<bool, u32> {
        self.state.gatherings.get(gid)?;
        leave(self.state, gid, self.me, event::END_PARTICIPATION, &message);
        Ok(true)
    }

    fn get_participants(&mut self, gid: u32, _only_active: bool) -> Result<Vec<u64>, u32> {
        Ok(self.state.gatherings.get(gid)?.participants.clone())
    }

    fn get_detailed_participants(
        &mut self,
        gid: u32,
        _only_active: bool,
    ) -> Result<Vec<ParticipantDetails>, u32> {
        self.details(gid)
    }

    fn get_participants_urls(&mut self, gids: Vec<u32>) -> Result<Vec<GatheringURLs>, u32> {
        Ok(gids
            .iter()
            .filter_map(|gid| {
                Some(GatheringURLs {
                    revision: 0,
                    gid: *gid,
                    urls: self.participant_urls(*gid).ok()?,
                })
            })
            .collect())
    }

    fn get_gathering_relations(&mut self, _id: u32, _descr: String) -> Result<String, u32> {
        Ok(String::new())
    }

    fn delete_from_deletions(&mut self, deletions: Vec<u32>, pid: u64) -> Result<(), u32> {
        self.state
            .gatherings
            .deletions
            .retain(|d| d.pid != pid || !deletions.contains(&d.gid));
        Ok(())
    }
}
