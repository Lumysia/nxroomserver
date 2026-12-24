use prost_reflect::Value;
use tonic::Code;

use super::super::{Asked, Look, calls, fields};
use super::{Game, Player, flag, game, named, number, player, request, text};

#[test]
fn waiting_members_of_one_group_are_paired_under_one_key() {
    let mut game = game();
    let (ann, bob, cat) = (player("ann"), player("bob"), player("cat"));
    let (club, mine) = game.open(&ann);
    let (other, alone) = game.open(&cat);
    let joined = game
        .ask(&bob, "JoinClub", &format!("parent = \"{club}\""))
        .unwrap();
    let theirs = text(&joined, "name");
    let seat = |game: &mut Game, member: &str| {
        game.ask(&ann, "GetSeat", &named(&format!("{member}/seat")))
            .unwrap()
    };

    let ready = game
        .ask(
            &ann,
            "Ready",
            &format!("name = \"{mine}\"\ndeck = {{ value = \"red\" }}"),
        )
        .unwrap();
    assert_eq!(
        (number(&ready, "state"), fields::get(&ready, "deck")),
        (2, Some(Value::Bytes("red".into())))
    );
    game.ask(&cat, "Ready", &named(&alone)).unwrap();
    let before = seat(&mut game, &mine);
    assert!(!before.has_field_by_name("table") && !text(&before, "etag").is_empty());
    assert!(!seat(&mut game, &alone).has_field_by_name("table"));

    let kept = game.ask(&bob, "Ready", &named(&theirs)).unwrap();
    assert_eq!(
        fields::get(&kept, "deck"),
        Some(Value::Bytes(Default::default()))
    );
    let (a, b) = (seat(&mut game, &mine), seat(&mut game, &theirs));
    assert!(!text(&a, "table").is_empty());
    assert_eq!(text(&a, "table"), text(&b, "table"));
    assert_ne!(text(&a, "etag"), text(&before, "etag"));
    assert!(a.has_field_by_name("update_time"));
    assert!(!seat(&mut game, &alone).has_field_by_name("table"));
    assert_ne!(other, club);

    game.ask(&ann, "Ready", &named(&mine)).unwrap();
    assert_eq!(text(&seat(&mut game, &mine), "table"), text(&a, "table"));
    let rested = game.ask(&ann, "Rest", &named(&mine)).unwrap();
    assert_eq!(
        fields::get(&rested, "deck"),
        Some(Value::Bytes("red".into()))
    );
    let cleared = seat(&mut game, &mine);
    assert!(!cleared.has_field_by_name("table"));
    assert_eq!(text(&cleared, "etag"), text(&a, "etag"));
    assert_eq!(text(&seat(&mut game, &theirs), "table"), text(&b, "table"));
}

#[test]
fn a_versioned_record_refuses_a_stale_change_and_tells_its_watchers() {
    let mut game = game();
    let ann = player("ann");
    let (_, mine) = game.open(&ann);
    let seat = format!("{mine}/seat");
    let Ok(Look::Changed(first, _)) = game.look(&ann, "WatchSeat", &seat, None) else {
        panic!("a new watcher is told at once");
    };
    assert!(
        matches!(game.look(&ann, "WatchSeat", &seat, Some(&first)), Ok(Look::Same(v)) if v == first)
    );

    let put = game
        .ask(
            &ann,
            "PutSeat",
            &format!("seat = {{ name = \"{seat}\", table = \"t1\" }}"),
        )
        .unwrap();
    assert_eq!(text(&put, "table"), "t1");
    let Ok(Look::Changed(second, _)) = game.look(&ann, "WatchSeat", &seat, Some(&first)) else {
        panic!("a change is told");
    };
    assert_eq!(second, text(&put, "etag"));

    let stale = game.ask(
        &ann,
        "Withdraw",
        &format!("name = \"{seat}\"\netag = \"{first}\""),
    );
    assert_eq!(stale.unwrap_err().code(), Code::Aborted);
    game.ask(
        &ann,
        "Withdraw",
        &format!("name = \"{seat}\"\netag = \"{second}\""),
    )
    .unwrap();
    let now = game.ask(&ann, "GetSeat", &named(&seat)).unwrap();
    assert!(now.has_field_by_name("none") && !now.has_field_by_name("table"));
    assert_ne!(text(&now, "etag"), second);
    game.ask(&ann, "Withdraw", &named(&seat)).unwrap();
}

#[test]
fn two_waiting_records_of_different_makers_exchange() {
    let mut game = game();
    let (ann, bob) = (player("ann"), player("bob"));
    let offer = |game: &mut Game, who: &Player, item: &str| {
        game.ask(who, "Offer", &format!("gift = {{ item = \"{item}\" }}"))
            .unwrap()
    };
    let first = offer(&mut game, &ann, "apple");
    assert_eq!(text(&first, "name"), "tenants/t-made/users/ann/gifts/ann1");
    assert_eq!(number(&first, "state"), 1);
    let second = offer(&mut game, &ann, "pear");
    assert_eq!(number(&second, "state"), 1);
    let waiting = game.look(&ann, "WatchGift", &text(&first, "name"), None);
    assert!(matches!(waiting, Ok(Look::Same(_))));

    let third = offer(&mut game, &bob, "plum");
    assert_eq!(number(&third, "state"), 2);
    assert_eq!(
        fields::get(&third, "item"),
        Some(Value::Bytes("apple".into()))
    );
    let Ok(Look::Done(news)) = game.look(&ann, "WatchGift", &text(&first, "name"), None) else {
        panic!("the exchange ends the watch");
    };
    assert!(flag(&news, "given"));
    assert_eq!(
        fields::get(&news, "gift.item"),
        Some(Value::Bytes("plum".into()))
    );
    let still = game.look(&ann, "WatchGift", &text(&second, "name"), None);
    assert!(matches!(still, Ok(Look::Same(_))));
    let none = game.look(
        &ann,
        "WatchGift",
        "tenants/t-made/users/ann/gifts/none",
        None,
    );
    assert_eq!(none.err().unwrap().code(), Code::NotFound);

    let (method, call) = game
        .title
        .method("made.club.v1.ClubService", "WatchGift")
        .unwrap();
    let request = request(&method, "");
    let asked = Asked {
        title: &game.title,
        who: &ann,
        method: &method,
        call,
        request: &request,
    };
    assert!(
        calls::idle(&asked, None)
            .unwrap()
            .has_field_by_name("waiting")
    );
}

#[test]
fn a_watch_tells_what_it_starts_on_and_that_a_record_is_absent() {
    let mut game = game();
    let (ann, bob) = (player("ann"), player("bob"));
    let name = "tenants/t-made/users/ann/gifts/ann1";
    let Ok(Look::Changed(absent, news)) = game.look(&ann, "FollowGift", name, None) else {
        panic!("an absent record is told, not refused");
    };
    assert!(flag(&news, "gone") && !news.has_field_by_name("gift"));
    let still = game.look(&ann, "FollowGift", name, Some(&absent));
    assert!(matches!(still, Ok(Look::Same(_))));

    game.ask(&ann, "Offer", "gift = { item = \"apple\" }")
        .unwrap();
    let Ok(Look::Changed(started, news)) = game.look(&ann, "FollowGift", name, Some(&absent))
    else {
        panic!("the record is told once it is there");
    };
    assert_eq!(
        fields::get(&news, "gift.item"),
        Some(Value::Bytes("apple".into()))
    );
    let still = game.look(&ann, "FollowGift", name, Some(&started));
    assert!(matches!(still, Ok(Look::Same(_))));

    game.ask(&bob, "Offer", "gift = { item = \"plum\" }")
        .unwrap();
    let Ok(Look::Done(news)) = game.look(&ann, "FollowGift", name, Some(&started)) else {
        panic!("the exchange ends the watch");
    };
    assert_eq!(
        fields::get(&news, "gift.item"),
        Some(Value::Bytes("plum".into()))
    );
}

#[test]
fn a_finished_record_counts_on_its_persons_tally() {
    let mut game = game();
    let (ann, bob) = (player("ann"), player("bob"));
    let card = game.ask(&ann, "CreateCard", "").unwrap();
    assert_eq!(text(&card, "name"), "tenants/t-made/users/ann/card");
    let other = game
        .ask(
            &bob,
            "CreateCard",
            "card = { name = \"tenants/current/users/current/card\" }",
        )
        .unwrap();
    let start = |game: &mut Game, forfeit: bool| {
        let request = format!(
            "parent = \"{}\"\nround = {{ forfeit = {forfeit} }}",
            text(&card, "name")
        );
        text(&game.ask(&ann, "StartRound", &request).unwrap(), "name")
    };
    let (won, lost) = (start(&mut game, false), start(&mut game, true));
    assert!(!flag(
        &game.ask(&ann, "EndRound", &named(&won)).unwrap(),
        "forfeit"
    ));
    assert!(flag(
        &game.ask(&ann, "EndRound", &named(&lost)).unwrap(),
        "forfeit"
    ));
    assert_eq!(
        game.ask(&ann, "EndRound", &named(&lost))
            .unwrap_err()
            .code(),
        Code::NotFound
    );
    let totals = |game: &Game, name: &str| {
        let card = &game.store.get("card", name).unwrap().message;
        (
            number(card, "totals.rounds"),
            number(card, "totals.forfeits"),
        )
    };
    assert_eq!(totals(&game, &text(&card, "name")), (2, 1));
    assert!(
        !game
            .store
            .get("card", &text(&other, "name"))
            .unwrap()
            .message
            .has_field_by_name("totals")
    );
}
