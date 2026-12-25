use super::*;

#[test]
fn every_pack_is_whole_and_from_or_into_english() {
    assert_eq!(packs().len(), 110);
    for pack in packs() {
        assert!(pack.from == HUB || pack.into == HUB, "{}", pack.id());
        let has = |kind| pack.pieces.iter().filter(|piece| piece.kind == kind).count();
        assert_eq!((has(Kind::Model), has(Kind::Shortlist)), (1, 1), "{}", pack.id());
        let apart = has(Kind::SourceVocabulary) == 1 && has(Kind::TargetVocabulary) == 1 && has(Kind::Vocabulary) == 0;
        assert!(apart || has(Kind::Vocabulary) == 1, "{}", pack.id());
        for piece in &pack.pieces {
            assert!(piece.sha256.len() == 64 && piece.path.starts_with("models/") && piece.path.ends_with(".gz"));
            assert!(piece.size > 0 && piece.packed > 0 && !piece.file().contains(['/', '\\']) && !piece.path.contains(".."));
        }
    }
}

#[test]
fn a_pair_goes_straight_or_through_english() {
    let ids = |from, into| route(from, into).map(|packs| packs.iter().map(|pack| pack.id()).collect::<Vec<_>>());
    assert_eq!(ids("en", "pt"), Some(vec!["en-pt".to_string()]));
    assert_eq!(ids("ja", "pt"), Some(vec!["ja-en".to_string(), "en-pt".to_string()]));
    assert_eq!(ids("pt", "pt"), None);
    assert_eq!(ids("xx", "pt"), None);
}

#[test]
fn what_two_languages_share_is_downloaded_once() {
    let ids: Vec<String> = needed(&["en", "es", "ja"], "pt").iter().map(|pack| pack.id()).collect();
    assert_eq!(ids, ["en-pt", "es-en", "ja-en"]);
    assert!(needed(&["pt"], "pt").is_empty());
}

#[test]
fn many_languages_can_be_read_in_portuguese() {
    let from = sources("pt");
    assert!(from.len() >= 50 && !from.contains(&"pt"));
    for name in ["en", "es", "fr", "de", "it", "ja", "ko", "zh", "ru", "ar"] {
        assert!(from.contains(&name), "{name}");
    }
}

#[test]
fn a_page_names_its_language_in_many_ways() {
    for (tag, name) in [("pt-BR", "pt"), ("EN_us", "en"), ("zh-TW", "zh_hant"), ("zh-Hans-CN", "zh"), ("sr-Latn", "hbs"), ("nn", "no"), ("fil", "tl"), ("iw", "he")] {
        assert_eq!(tongue(tag), Some(name), "{tag}");
    }
    assert_eq!((tongue(""), tongue("x-default"), tongue("tlh")), (None, None, None));
    // Croatian and Serbian are read alike and written apart.
    assert_eq!((tongue_into("hr-HR"), tongue_into("sr"), tongue_into("pt-BR")), (Some("hr"), Some("sr"), Some("pt")));
}

#[test]
fn a_text_tells_its_language() {
    for (text, name) in [
        ("The council said that the bridge would be closed for repairs and that drivers have to take another road until the end of the year.", "en"),
        ("A prefeitura disse que a ponte vai ficar fechada para obras e que os motoristas não têm outro caminho, mas isso foi avisado com antecedência.", "pt"),
        ("El ayuntamiento dijo que el puente estará cerrado por obras y que los conductores tienen que ir por otra carretera hasta el final del año, pero sin peaje.", "es"),
        ("La mairie a dit que le pont est fermé pour des travaux et que les conducteurs doivent prendre une autre route avec leur voiture dans les mois qui viennent.", "fr"),
        ("Die Stadt hat gesagt, dass die Brücke für Arbeiten geschlossen wird und dass die Fahrer eine andere Straße nehmen, auch wenn sie nicht wollen.", "de"),
        ("Il comune ha detto che il ponte è chiuso per lavori e che gli automobilisti non hanno una strada più breve, ma questo è stato detto anche alla radio.", "it"),
        ("市は橋を修理のために閉鎖すると発表しました。運転手は別の道を通る必要があります。", "ja"),
        ("市政府表示，这座桥将关闭维修，司机必须走另一条路，直到年底为止。", "zh"),
        ("시는 다리가 수리를 위해 폐쇄될 것이라고 말했다. 운전자는 다른 길로 가야 한다.", "ko"),
        ("Власти сказали, что мост закрыт на ремонт и что водители не могут проехать, но это только до конца года, как и было.", "ru"),
    ] {
        assert_eq!(told_by(text), Some(name));
    }
    assert_eq!((told_by("OK"), told_by("iPhone 17 Pro Max 256 GB"), told_by("")), (None, None, None));
}

#[test]
fn the_words_of_a_page_go_before_what_it_says_of_itself() {
    let portuguese = "Este site foi feito com um modelo que não diz a língua em que ele está, mas o texto é para quem fala português, como você.";
    assert_eq!(page_tongue("en", portuguese), Some("pt"));
    assert_eq!(page_tongue("fr", "OK"), Some("fr"));
    assert_eq!(page_tongue("", "OK"), None);
}

#[test]
fn a_page_is_offered_or_left() {
    let mut set = TranslateSettings::default();
    let pt = Reader::new(Language::PtBr, "pt-BR");
    assert_eq!(set.plan("en", pt, true), Plan::Offer);
    assert_eq!(set.plan("en", pt, false), Plan::Quiet, "its site is left as it is");
    assert_eq!(set.plan("pt", pt, true), Plan::Quiet);
    set.leave("en", true);
    assert_eq!(set.plan("en", pt, true), Plan::Quiet);
    set.leave("en", false);
    assert_eq!(set.plan("en", pt, true), Plan::Offer);
    set.quiet = true;
    assert_eq!(set.plan("en", pt, true), Plan::Quiet, "who wants no button is told nothing");
}

#[test]
fn it_reads_in_sonaris_language_until_another_is_chosen() {
    let mut set = TranslateSettings::default();
    for lang in Language::ALL {
        // Windows in a language that Sonari speaks does not go before the one it was put in.
        for windows in ["en-US", "pt-BR", "de-DE", "", "tlh"] {
            let reader = Reader::new(lang, windows);
            assert_eq!((Some(set.target(reader)), reader.of_windows), (tongue(lang.code()), false), "{lang:?} on {windows}");
        }
    }
    set.into = Some("es".to_string());
    assert_eq!(set.target(Reader::new(Language::PtBr, "pt-BR")), "es");
}

#[test]
fn who_has_windows_in_a_language_sonari_does_not_speak_reads_in_it() {
    let mut set = TranslateSettings::default();
    for (windows, into) in [("ja-JP", "ja"), ("ko-KR", "ko"), ("zh-TW", "zh_hant"), ("nb-NO", "no"), ("hr-HR", "hr"), ("sr-Latn-RS", "sr"), ("ru", "ru")] {
        let reader = Reader::new(Language::EnUs, windows);
        assert_eq!((set.target(reader), reader.of_windows), (into, true), "{windows}");
        let own = tongue(windows).expect("known");
        assert_eq!(set.plan(own, reader, true), Plan::Quiet, "{windows}: it is read as it is");
        assert_eq!(set.plan("en", reader, true), Plan::Offer, "{windows}");
        assert!(!set.sources(reader).contains(&own) && set.sources(reader).contains(&"en"), "{windows}");
        // Sonari put in a language on purpose says what is read.
        let chosen = Reader::new(Language::PtBr, windows);
        assert_eq!((set.target(chosen), chosen.of_windows, set.plan(own, chosen, true)), ("pt", false, Plan::Offer), "{windows}");
    }
    // Nothing translates into simplified Chinese: the rest comes in English, and Chinese stays.
    let chinese = Reader::new(Language::EnUs, "zh-CN");
    assert_eq!((set.target(chinese), chinese.of_windows), ("en", false));
    assert_eq!((set.plan("zh", chinese, true), set.plan("ja", chinese, true)), (Plan::Quiet, Plan::Offer));
    assert!(!set.sources(chinese).contains(&"zh"));
    // Who chose what to read in is taken at their word.
    set.into = Some("en".to_string());
    let reader = Reader::new(Language::EnUs, "ja-JP");
    assert_eq!((set.target(reader), set.plan("ja", reader, true)), ("en", Plan::Offer));
    assert!(set.sources(reader).contains(&"ja"));
}

#[test]
fn an_old_file_or_a_broken_one_loads() {
    let old: TranslateSettings = serde_json::from_str("{}").expect("empty");
    assert_eq!(old, TranslateSettings::default());
    let mut odd: TranslateSettings = serde_json::from_str(r#"{"into":"tlh","never":["en","en","zz"],"automatic":true}"#).expect("odd");
    odd.sanitize();
    assert_eq!((odd.into, odd.never), (None, vec!["en".to_string()]));
}

#[test]
fn a_button_says_whole_megabytes() {
    assert_eq!((megabytes(0), megabytes(1), megabytes(25_900_000)), (0, 1, 26));
}

#[test]
fn every_language_there_is_has_a_name_in_every_language_of_sonari() {
    use crate::i18n::{Language, sonari_strings_in};
    let all: std::collections::BTreeSet<&str> = packs().iter().flat_map(|pack| [pack.from, pack.into]).collect();
    for lang in Language::ALL {
        let tongues = sonari_strings_in(lang).tongues;
        for code in &all {
            assert!(!name_of(tongues, code).is_empty(), "{lang:?} has no name for {code}");
        }
        let named = all.iter().map(|code| name_of(tongues, code)).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(named.len(), all.len(), "{lang:?} calls two languages the same");
    }
    let t = sonari_strings_in(Language::PtBr).tongues;
    assert_eq!((name_of(t, "en"), name_alone(t, "en"), name_of(t, "tlh")), ("inglês", "Inglês".to_string(), ""));
    // An accent does not send a name to the end.
    assert_eq!(by_name(t, &["vi", "ar", "af", "no", "id"]), ["af", "ar", "id", "no", "vi"]);
}
