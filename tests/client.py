#!/usr/bin/env python3
import argparse
import base64
import json

import anyio
from anynet import tls
from nintendo.nex import authentication, backend, common, matchmaking, notification, ranking2, secure, settings

_tls_init = tls.TLSContext.__init__


def _trusting_init(self):
    _tls_init(self)
    self.disable_verification()


tls.TLSContext.__init__ = _trusting_init


def id_token(person, device):
    def part(value):
        return base64.urlsafe_b64encode(json.dumps(value).encode()).rstrip(b"=").decode()
    return part({"alg": "RS256"}) + "." + part({"sub": "%016x" % person, "di": "%016x" % device, "typ": "id_token"}) + ".sig"


def auth_info(person, device):
    info = authentication.AuthenticationInfo()
    info.token = id_token(person, device)
    info.ngs_version = 4
    info.token_type = 2
    info.server_version = 0
    return info


class Events(notification.NotificationServer):
    def __init__(self):
        super().__init__()
        self.events = []
        self.arrived = anyio.Event()

    async def process_notification_event(self, client, event):
        self.events.append((event.type, event.param1, event.param2))
        self.arrived.set()


def auto_param(game_id, rule_no):
    session = matchmaking.MatchmakeSession()
    session.min_participants = 2
    session.max_participants = 4
    session.game_mode = 1
    session.attribs = [game_id, rule_no, 0, 0, 0, 0]
    session.flags = 0x200
    criteria = matchmaking.MatchmakeSessionSearchCriteria()
    criteria.attribs = [str(game_id), str(rule_no), "", "", "", ""]
    criteria.game_mode = "1"
    criteria.min_participants = ""
    criteria.max_participants = ""
    criteria.matchmake_system = ""
    criteria.vacant_only = True
    criteria.exclude_locked = True
    criteria.exclude_non_host_pid = True
    criteria.selection_method = 0
    criteria.vacant_participants = 1
    criteria.exclude_user_password = True
    criteria.exclude_system_password = True
    criteria.refer_gid = 0
    criteria.codeword = ""
    criteria.range = common.ResultRange(0, 10)
    param = matchmaking.AutoMatchmakeParam()
    param.session = session
    param.participants = []
    param.gid_for_participation_check = 0
    param.options = 0
    param.join_message = "hi"
    param.num_participants = 1
    param.search_criteria = [criteria]
    param.target_gids = []
    return param


pids = {}


async def lookup(port, person):
    s = settings.load("switch")
    s.configure("", 40603, 0)
    async with backend.connect(s, "127.0.0.1", port) as be:
        pid = await be._auth_proto_nx.get_pid(str(person))
        name = await be._auth_proto_nx.get_name(pid)
        return pid, name


async def player(port, person, device, events, game_id, joined, done):
    s = settings.load("switch")
    s.configure("", 40603, 0)
    async with backend.connect(s, "127.0.0.1", port) as be:
        async with be.login(str(person), auth_info=auth_info(person, device), servers=[events]) as client:
            pid = client.pid()
            sc = secure.SecureConnectionClient(client)
            reg = await sc.register([common.StationURL("udp", address="10.13.0.%d" % device, port=5000, type=3)])
            assert reg.public_station["PID"] == pid
            mm = matchmaking.MatchmakeExtensionClient(client)
            session = await mm.auto_matchmake_with_param_postpone(auto_param(game_id, 3))
            urls = await matchmaking.MatchMakingClient(client).get_session_urls(session.id)
            print("player %#x in gathering %d (%d players), host urls %s" % (pid, session.id, session.num_participants, [str(u) for u in urls]))
            boards = ranking2.Ranking2Client(client)
            score = ranking2.Ranking2ScoreData()
            score.misc, score.category, score.score = 0, game_id, device
            await boards.put_score([score], 0)
            get = ranking2.Ranking2GetParam()
            get.unique_id, get.pid, get.category, get.offset, get.count = 0, 0, game_id, 0, 10
            get.sort_flags, get.option_flags, get.mode, get.seasons_to_go_back = 0, 0, 0, 0
            board = await boards.get_ranking(get)
            assert pid in [row.pid for row in board.data], board.data
            joined.append(session)
            pids.setdefault(person, set()).add(pid)
            await done.wait()


async def main():
    p = argparse.ArgumentParser()
    p.add_argument("port", type=int)
    args = p.parse_args()
    host_events, guest_events, other_events = Events(), Events(), Events()
    joined, done = [], anyio.Event()
    async with anyio.create_task_group() as tg:
        tg.start_soon(player, args.port, 0x4E58000000000001, 1, host_events, 7, joined, done)
        with anyio.fail_after(10):
            while len(joined) < 1:
                await anyio.sleep(0.05)
        tg.start_soon(player, args.port, 0x4E58000000000001, 2, guest_events, 7, joined, done)
        tg.start_soon(player, args.port, 0x4E58000000000003, 3, other_events, 9, joined, done)
        with anyio.fail_after(10):
            while len(joined) < 3:
                await anyio.sleep(0.05)
            await host_events.arrived.wait()
            found, name = await lookup(args.port, 0x4E58000000000001)
            assert found in pids[0x4E58000000000001] and name == str(0x4E58000000000001), (found, name, pids)
            missing, _ = await lookup(args.port, 12345)
            assert missing == 0
            print("friend lookup", hex(found), name)
        done.set()
    by_game = {}
    for s in joined:
        by_game.setdefault(s.attribs[0], set()).add(s.id)
    assert len(by_game[7]) == 1 and by_game[7] != by_game[9], by_game
    assert len({s.owner for s in joined}) == 2, [s.owner for s in joined]
    assert any(e[0] == 3001 and e[1] == joined[0].id and e[2] != joined[0].owner for e in host_events.events), host_events.events
    print("host saw", host_events.events)
    print("ok")


if __name__ == "__main__":
    anyio.run(main)
