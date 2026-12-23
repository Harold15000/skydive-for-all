//! The text of the agent that opens the app with the session of the Mac. It does not depend on the Mac: it is tested on any
//! system.

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// `app` is the path of the app and its identifier; without it, `exe` starts alone.
pub fn agent(app: Option<(&str, &str)>, exe: &str) -> String {
    let label = app.map_or(tech_name!(), |(_, id)| id);
    let program: Vec<&str> = match app {
        // Without bringing it to the front.
        Some((path, _)) => vec!["/usr/bin/open", "-g", path, "--args", crate::BACKGROUND],
        None => vec![exe, crate::BACKGROUND],
    };
    let arguments: String = program.iter().map(|a| format!("    <string>{}</string>\n", escaped(a))).collect();
    // With it, Login Items says the name of the app and not that of `open`.
    let owner = app.map_or(String::new(), |(_, id)| {
        format!("  <key>AssociatedBundleIdentifiers</key>\n  <string>{}</string>\n", escaped(id))
    });
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{}</string>\n{owner}  <key>ProgramArguments</key>\n  \
         <array>\n{arguments}  </array>\n  <key>RunAtLoad</key>\n  <true/>\n  <key>LimitLoadToSessionType</key>\n  \
         <string>Aqua</string>\n</dict>\n</plist>\n",
        escaped(label)
    )
}

/// Whether the text of an agent opens this app (its path) or this program, and not another copy.
pub fn opens(text: &str, path: &str) -> bool {
    text.contains(&format!("<string>{}</string>", escaped(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_one_app_and_no_other_copy() {
        let text = agent(Some(("/Applications/Tom & Ana.app", "org.example.app")), "/x");
        assert!(opens(&text, "/Applications/Tom & Ana.app"));
        assert!(!opens(&text, "/Volumes/New/Tom & Ana.app") && !opens(&text, "/x"));
        assert!(opens(&agent(None, "/x"), "/x"));
    }

    #[test]
    fn it_opens_the_app_as_finder_does() {
        let text = agent(Some(("/Applications/Tom & Ana.app", "org.example.app")), "/x");
        for line in [
            "<string>org.example.app</string>",
            "<key>AssociatedBundleIdentifiers</key>",
            "    <string>/usr/bin/open</string>\n    <string>-g</string>\n    <string>/Applications/Tom &amp; Ana.app</string>\n    \
             <string>--args</string>\n    <string>--background</string>\n",
            "<key>RunAtLoad</key>\n  <true/>",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
        let alone = agent(None, "/opt/skydive");
        assert!(alone.contains("    <string>/opt/skydive</string>\n    <string>--background</string>\n") && !alone.contains("Associated"));
    }
}
