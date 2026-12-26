//! The apps of other makers that many iPhones have, by the names that people give them.

/// The identifiers are the ones of the App Store of Spain. The name under an icon is often shorter than the one that is said, as «Chrome»
/// for Google Chrome, and iOS has no other to give.
const KNOWN: &[(&str, &str)] = &[
    ("net.whatsapp.WhatsApp", "whatsapp|whatsapp messenger|wasap|guasap"),
    ("net.whatsapp.WhatsAppSMB", "whatsapp business|whatsapp empresa|whatsapp de empresa"),
    ("ph.telegra.Telegraph", "telegram|telegram messenger"),
    ("org.whispersystems.signal", "signal"),
    ("com.facebook.Messenger", "messenger|facebook messenger|messenger de facebook"),
    ("com.facebook.Facebook", "facebook"),
    ("com.burbn.instagram", "instagram|insta"),
    ("com.burbn.barcelona", "threads"),
    ("com.zhiliaoapp.musically", "tiktok"),
    ("com.atebits.Tweetie2", "x|twitter"),
    ("com.toyopagroup.picaboo", "snapchat"),
    ("com.linkedin.LinkedIn", "linkedin"),
    ("com.reddit.Reddit", "reddit"),
    ("pinterest", "pinterest"),
    ("com.hammerandchisel.discord", "discord"),
    ("tv.twitch", "twitch"),
    ("com.openai.chat", "chatgpt"),
    ("com.anthropic.claude", "claude"),
    ("com.google.gemini", "google gemini|gemini"),
    ("com.google.GoogleMobile", "google|buscador de google"),
    ("com.google.chrome.ios", "google chrome|chrome"),
    ("com.google.ios.youtube", "youtube"),
    ("com.google.ios.youtubemusic", "youtube music|yt music"),
    ("com.google.ios.youtubekids", "youtube kids"),
    ("com.google.ios.ytcreator", "youtube studio"),
    ("com.google.Maps", "google maps|mapas de google"),
    ("com.google.Gmail", "gmail|google mail|correo de google"),
    ("com.google.Drive", "google drive"),
    ("com.google.photos", "google photos|google fotos|google foto|fotos de google"),
    ("com.google.calendar", "google calendar|google kalender|google agenda|calendario de google"),
    (
        "com.google.Translate",
        "google translate|google traductor|traductor de google|google traduction|google ubersetzer|google tradutor|google traduttore",
    ),
    ("com.google.Tachyon", "google meet|meet"),
    ("com.google.Dynamite", "google chat"),
    ("com.google.Docs", "google docs|documentos de google"),
    ("com.google.Sheets", "google sheets|hojas de calculo de google"),
    ("com.google.Slides", "google slides|presentaciones de google"),
    ("com.google.Keep", "google keep"),
    ("com.google.tasks", "google tasks"),
    ("com.google.Chromecast", "google home"),
    ("com.google.b612", "google earth"),
    ("com.google.GoogleDigitalEditions", "google news|google noticias"),
    ("com.google.one", "google one"),
    ("com.google.Classroom", "google classroom"),
    ("com.amazon.AmazonUK", "amazon|amazon shopping|amazon compras"),
    ("com.amazon.aiv.AIVApp", "prime video|amazon prime video|amazon prime"),
    ("com.amazon.mp3.AmazonCloudPlayer", "amazon music"),
    ("com.amazon.CloudDrivePhotos", "amazon photos|amazon fotos"),
    ("com.amazon.echo", "alexa|amazon alexa"),
    ("com.amazon.Lassen", "kindle|amazon kindle"),
    ("com.secondhanding.WallaPop", "wallapop"),
    ("lt.manodrabuziai.fr", "vinted"),
    ("com.einnovation.temu", "temu"),
    ("com.alibaba.iAliexpress", "aliexpress"),
    ("zzkko.com.ZZKKO", "shein"),
    ("com.ebay.iphone", "ebay"),
    ("com.spotify.client", "spotify"),
    ("com.netflix.Netflix", "netflix"),
    ("com.wbd.stream", "hbo max|hbo"),
    ("com.disney.disneyplus", "disney|disney plus"),
    ("com.waze.iphone", "waze"),
    ("com.ubercab.UberClient", "uber"),
    ("com.ubercab.UberEats", "uber eats"),
    ("com.cabify.iosrider", "cabify"),
    ("ee.mtakso.client", "bolt"),
    ("com.glovo.glovo", "glovo"),
    ("com.justeat.JUSTEAT", "just eat"),
    ("com.microsoft.Office.Outlook", "outlook|microsoft outlook"),
    ("com.microsoft.skype.teams", "teams|microsoft teams"),
    ("com.microsoft.Office.Word", "word|microsoft word"),
    ("com.microsoft.Office.Excel", "excel|microsoft excel"),
    ("com.microsoft.Office.Powerpoint", "powerpoint|microsoft powerpoint"),
    ("com.microsoft.msedge", "edge|microsoft edge"),
    ("us.zoom.videomeetings", "zoom|zoom workplace"),
    // Of Apple, with its name before theirs, which is not under the icon either.
    ("com.apple.Music", "apple music"),
    ("com.apple.Maps", "apple maps|mapas de apple"),
    ("com.apple.tv", "apple tv"),
];

/// The one of a business, which whoever has no other calls as this one.
const WHATSAPP: (&str, &str) = ("net.whatsapp.WhatsApp", "net.whatsapp.WhatsAppSMB");

/// Whether the one that is called so may be this one, if there is no other.
pub fn is_also(asked: &[String], id: &str) -> bool {
    id_of(asked) == Some(WHATSAPP.0) && id.eq_ignore_ascii_case(WHATSAPP.1)
}

/// The identifier of the one that people call so, with its words apart or together, and its usual name.
pub fn find(asked: &[String]) -> Option<(&'static str, &'static str)> {
    let called = asked.concat();
    let is_it = |names: &str| names.split('|').any(|name| name.replace(' ', "") == called);
    let (id, names) = KNOWN.iter().find(|(_, names)| is_it(names))?;
    Some((id, names.split('|').next().unwrap_or_default()))
}

pub fn id_of(asked: &[String]) -> Option<&'static str> {
    find(asked).map(|(id, _)| id)
}

/// Whether the one that is called so is surely not this one, however alike they are called: «YouTube Music» is not YouTube, and «Mapas de
/// Google» is not the one of Apple. The same app can have another identifier in another country.
pub fn is_another(asked: &[String], id: &str) -> bool {
    let is_known = || id.starts_with("com.apple.") || KNOWN.iter().any(|(its, _)| its.eq_ignore_ascii_case(id));
    id_of(asked).is_some_and(|its| !its.eq_ignore_ascii_case(id)) && is_known()
}

#[cfg(test)]
mod tests {
    use super::super::apps::{self, words};
    use super::super::guard;
    use super::super::link::App;
    use super::*;

    /// Called as iOS shows them under their icons, which is not how people call them.
    const ON_A_PHONE: &[(&str, &str)] = &[
        ("com.apple.Preferences", "Ajustes"),
        ("com.apple.Music", "Música"),
        ("com.apple.Maps", "Mapas"),
        ("com.google.GoogleMobile", "Google"),
        ("com.google.ios.youtube", "YouTube"),
        ("com.google.ios.youtubemusic", "YT Music"),
        ("com.google.chrome.ios", "Chrome"),
        ("com.google.gemini", "Gemini"),
        ("com.google.Drive", "Drive"),
        ("com.google.photos", "Google Fotos"),
        ("com.google.Translate", "Traductor"),
        ("net.whatsapp.WhatsApp", "WhatsApp"),
        ("net.whatsapp.WhatsAppSMB", "WA Business"),
        ("com.facebook.Facebook", "Facebook"),
        ("com.facebook.Messenger", "Messenger"),
        ("com.burbn.instagram", "Instagram"),
        ("com.zhiliaoapp.musically", "TikTok"),
        ("com.atebits.Tweetie2", "X"),
        ("com.openai.chat", "ChatGPT"),
        ("com.amazon.AmazonUK", "Amazon"),
        ("com.amazon.aiv.AIVApp", "Prime Video"),
        ("com.ubercab.UberClient", "Uber"),
        ("com.ubercab.UberEats", "Uber Eats"),
        ("com.wbd.stream", "HBO Max"),
        ("com.microsoft.Office.Outlook", "Outlook"),
        ("com.microsoft.skype.teams", "Teams"),
    ];

    fn listed<'a>(apps: impl IntoIterator<Item = &'a (&'a str, &'a str)>) -> Vec<App> {
        apps.into_iter().map(|(id, name)| App { id: (*id).into(), name: (*name).into() }).collect()
    }

    fn opened(name: &str, installed: &[App]) -> Option<String> {
        apps::find(name, installed).map(|app| app.id)
    }

    #[test]
    fn an_app_is_found_by_what_people_call_it_whatever_is_under_its_icon() {
        let phone = listed(ON_A_PHONE);
        for (said, id) in [
            ("Google Chrome", "com.google.chrome.ios"),
            ("Google Gemini", "com.google.gemini"),
            ("Google Drive", "com.google.Drive"),
            ("Google Photos", "com.google.photos"),
            ("Google Translate", "com.google.Translate"),
            ("Traductor de Google", "com.google.Translate"),
            ("Google", "com.google.GoogleMobile"),
            ("YouTube", "com.google.ios.youtube"),
            ("YouTube Music", "com.google.ios.youtubemusic"),
            ("WhatsApp", "net.whatsapp.WhatsApp"),
            ("WhatsApp Messenger", "net.whatsapp.WhatsApp"),
            ("WhatsApp Business", "net.whatsapp.WhatsAppSMB"),
            ("Facebook Messenger", "com.facebook.Messenger"),
            ("Twitter", "com.atebits.Tweetie2"),
            ("insta", "com.burbn.instagram"),
            ("Amazon Prime Video", "com.amazon.aiv.AIVApp"),
            ("Amazon Shopping", "com.amazon.AmazonUK"),
            ("Uber Eats", "com.ubercab.UberEats"),
            ("HBO", "com.wbd.stream"),
            ("Microsoft Outlook", "com.microsoft.Office.Outlook"),
            ("Microsoft Teams", "com.microsoft.skype.teams"),
            ("Apple Music", "com.apple.Music"),
            ("Apple Maps", "com.apple.Maps"),
        ] {
            assert_eq!(opened(said, &phone).as_deref(), Some(id), "{said}");
        }
    }

    #[test]
    fn a_name_is_the_same_with_its_words_apart_or_together() {
        let phone = listed(ON_A_PHONE);
        for (said, id) in [
            ("chat gpt", "com.openai.chat"),
            ("Tik Tok", "com.zhiliaoapp.musically"),
            ("you tube", "com.google.ios.youtube"),
            ("Whats App", "net.whatsapp.WhatsApp"),
        ] {
            assert_eq!(opened(said, &phone).as_deref(), Some(id), "{said}");
        }
    }

    #[test]
    fn one_that_is_not_there_is_not_another_of_the_same_maker() {
        let not_there = [
            ("YouTube Music", "com.google.ios.youtubemusic"),
            ("Google Gemini", "com.google.gemini"),
            ("Google Chrome", "com.google.chrome.ios"),
            ("Facebook Messenger", "com.facebook.Messenger"),
            ("Amazon Prime Video", "com.amazon.aiv.AIVApp"),
            ("WhatsApp Business", "net.whatsapp.WhatsAppSMB"),
            ("Uber Eats", "com.ubercab.UberEats"),
            ("Mapas de Google", "com.google.Maps"),
        ];
        for (said, id) in not_there {
            let phone = listed(ON_A_PHONE.iter().filter(|(its, _)| *its != id));
            assert_eq!(opened(said, &phone), None, "{said}");
        }
    }

    #[test]
    fn who_only_has_the_whatsapp_of_a_business_calls_it_whatsapp() {
        for name in ["WA Business", "WhatsApp Business"] {
            let phone = listed(&[("com.apple.Preferences", "Settings"), ("net.whatsapp.WhatsAppSMB", name)]);
            for said in ["WhatsApp", "wasap", "WhatsApp Business"] {
                assert_eq!(opened(said, &phone).as_deref(), Some("net.whatsapp.WhatsAppSMB"), "{said}, with {name}");
            }
        }
        // With both, each one is the one that it says.
        assert_eq!(opened("WhatsApp", &listed(ON_A_PHONE)).as_deref(), Some("net.whatsapp.WhatsApp"));
    }

    #[test]
    fn one_of_another_country_is_found_by_its_name() {
        let phone = listed(&[("com.apple.Preferences", "Settings"), ("com.amazon.Amazon", "Amazon")]);
        assert_eq!(opened("Amazon Shopping", &phone).as_deref(), Some("com.amazon.Amazon"));
    }

    #[test]
    fn one_is_tried_where_ios_does_not_say_which_ones_there_are() {
        let some = listed(&[("net.whatsapp.WhatsApp", "WhatsApp")]);
        assert_eq!(opened("Google Chrome", &some).as_deref(), Some("com.google.chrome.ios"));
        assert_eq!(opened("Spotify", &listed(ON_A_PHONE)), None, "that list is whole, and it is not in it");
    }

    /// The core refuses the ones that the person has put in `blocked_apps` by that name too.
    #[test]
    fn one_that_nobody_lists_goes_by_its_usual_name_whatever_it_was_asked_for_as() {
        for (said, name) in [("insta", "instagram"), ("wasap", "whatsapp"), ("Twitter", "x"), ("Prime Video de Amazon", ""), ("yt music", "youtube music")] {
            assert_eq!(apps::find(said, &[]).map(|app| app.name).unwrap_or_default(), name, "{said}");
        }
    }

    #[test]
    fn each_name_is_of_one_and_none_of_them_is_only_for_the_person() {
        let mut names: Vec<&str> = KNOWN.iter().flat_map(|(_, names)| names.split('|')).collect();
        for name in &names {
            assert_eq!(words(name).join(" "), *name, "as they are compared");
        }
        for (id, names) in KNOWN {
            assert!(names.split('|').all(|name| !guard::is_off_limits(id, name)), "{id}");
        }
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all, "a name of two apps");
    }
}
