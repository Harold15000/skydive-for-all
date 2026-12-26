//! What the engine says speaks of a computer: of a key to hold, of clicks and of the script that starts the hand. In the phone there is
//! a button, there are fingers, and the hand is started from a Mac. What the person says, what the model answers and the names of things never
//! come here.

use crate::app::{Screen, voice_lost};
use crate::companion::GateState;
use crate::locale::Locale;
use crate::phone::link::Trouble;
use crate::run::hud::Tone;
use serde_json::{Value, json};

/// What is said on a computer and what is said here, in English and in Spanish. Where one is a part of another, the longest goes first.
const OTHERS: &[([&str; 2], [&str; 2])] = &[
    (
        ["Simulated model, no voice. Click here to type a task.", "Simulated model, no voice. Type a task."],
        ["Modelo simulado, sin voz. Haz clic aquí para escribir la tarea.", "Modelo simulado, sin voz. Escribe la tarea."],
    ),
    (
        ["Add your OpenAI API key to start: click here and choose Settings.", "Add your OpenAI API key in Settings to start."],
        ["Falta tu clave de OpenAI: haz clic aquí y ponla en Ajustes.", "Para empezar, pon tu clave de OpenAI en Ajustes."],
    ),
    (
        ["Could not open the microphone", "a call may be using the microphone, or you have not let the app listen"],
        ["No se pudo abrir el micrófono", "puede que una llamada use el micrófono, o que no dejes escuchar a la app"],
    ),
    // Whoever was talking to it from another app wants that again, not to write.
    (["Hands-free stopped. You can type the task.", "Hands-free stopped. Turn it on again when you want."], [
        "Manos libres se paró. Puedes escribir la tarea.",
        "Manos libres se paró. Enciéndelo otra vez cuando quieras.",
    ]),
    (["You clicked.", "You came back to the app."], ["Hiciste clic.", "Volviste a la app."]),
    (["You pressed Esc.", "You came back to the app."], ["Pulsaste Esc.", "Volviste a la app."]),
    (["Stopped: the computer is locked, and nothing is typed on the lock screen.", "The iPhone is locked, or its notices are open."], [
        "Paré: el ordenador está bloqueado, y no escribo en la pantalla de bloqueo.",
        "El iPhone está bloqueado, o tiene abiertos los avisos.",
    ]),
    (["before double-clicking", "before tapping twice"], ["antes de hacer doble clic", "antes de tocar dos veces"]),
    (["after double-clicking", "after tapping twice"], ["después de hacer doble clic", "después de tocar dos veces"]),
    (["before right-clicking", "before holding a finger"], ["antes de hacer clic derecho", "antes de mantener el dedo"]),
    (["after right-clicking", "after holding a finger"], ["después de hacer clic derecho", "después de mantener el dedo"]),
    (["before clicking", "before tapping"], ["antes de hacer clic", "antes de tocar"]),
    (["after clicking", "after tapping"], ["después de hacer clic", "después de tocar"]),
    (["holding the mouse button", "dragging"], ["arrastrar", "arrastrar"]),
    (["releasing the mouse button", "dragging"], ["arrastrar", "arrastrar"]),
    (["It is working. Press Esc or “Stop”, and then change it.", "It is working. Stop it, and then change it."], [
        "Está trabajando. Pulsa Esc o «Parar» y entonces cámbialo.",
        "Está trabajando. Páralo y entonces cámbialo.",
    ]),
    (
        ["The iPhone does not answer: the hand is not running. Run phone/ios/start.", "The hand is not running. Start it from your Mac."],
        ["El iPhone no contesta: la mano no está en marcha. Ejecuta phone/ios/start.", "La mano no está en marcha. Arráncala desde tu Mac."],
    ),
    (
        [
            "The iPhone does not answer: the hand is of another version. Run phone/ios/start again.",
            "The hand is of another version. Install it again from your Mac.",
        ],
        [
            "El iPhone no contesta: la mano es de otra versión. Ejecuta phone/ios/start otra vez.",
            "La mano es de otra versión. Instálala otra vez desde tu Mac.",
        ],
    ),
    (
        ["The iPhone does not know this computer any more. Run phone/ios/start again.", "The hand does not know this app. Start it again from your Mac."],
        ["El iPhone ya no conoce este ordenador. Ejecuta phone/ios/start otra vez.", "La mano no conoce esta app. Arráncala otra vez desde tu Mac."],
    ),
    (["The iPhone does not answer:", "The hand does not answer:"], ["El iPhone no contesta:", "La mano no contesta:"]),
];

/// How to begin, which is what it says when there is nothing else to say. `key`: how the key to talk is called on a computer.
fn is_hint(text: &str, lang: Locale, key: &str) -> bool {
    text == lang.talk_hint(lang.talk_key(key))
}

/// The same, for whoever has the phone in their hand.
pub fn of_the_phone(text: &str, lang: Locale, key: &str) -> String {
    if is_hint(text, lang, key) {
        return lang.text("Hold the button and talk, or type a task.", "Mantén el botón y habla, o escribe la tarea.").into();
    }
    let key = lang.talk_key(key);
    if text == format!("{} {key}", lang.text("While you hold", "Mientras mantienes")) {
        return lang.text("While you hold the button", "Mientras mantienes el botón").into();
    }
    let held = [lang.text("Hold", "Mantén"), key].join(" ");
    let text = text.replace(&held, lang.text("Hold the button", "Mantén el botón"));
    OTHERS.iter().fold(text, |text, (en, es)| {
        let [theirs, ours] = if lang == Locale::En { en } else { es };
        text.replace(theirs, ours)
    })
}

/// Why the hand is not there, for the person.
pub fn of_the_hand(trouble: &Trouble, lang: Locale) -> String {
    let told = crate::phone::sentence(&lang.diagnostic(&trouble.for_user()));
    of_the_phone(&told, lang, "")
}

/// Why it begins nothing, if iOS does not let it go on behind other apps.
pub fn suspended(lang: Locale) -> &'static str {
    lang.text(
        "iOS does not let it go on when you leave the app. With Hands-free on, it can.",
        "iOS no la deja seguir cuando sales de la app. Con Manos libres puesto, sí puede.",
    )
}

/// What somebody has said, and not the app.
fn is_quoted(text: &str) -> bool {
    text.starts_with(['“', '«'])
}

/// It thinks or acts, or is about to, and there will be an end to tell.
pub fn is_at_work(screen: &Screen) -> bool {
    screen.said || (screen.active && matches!(screen.gate, GateState::Thinking | GateState::Working))
}

/// What there is to show instead of that it is done, while it looks at whether it is.
pub fn checking(done: &Screen, lang: Locale) -> Screen {
    Screen {
        title: lang.text("Checking", "Comprobando").into(),
        detail: Some(lang.text("Making sure it worked", "Mirando si ha salido bien").into()),
        tone: Tone::Accent,
        active: true,
        gate: GateState::Working,
        lost: None,
        ..done.clone()
    }
}

/// Whether this is an end that is told to whoever is in another app: the one of what it was doing, the one of what they have talked over while it was
/// being checked, or that it does not listen any more and it was not them who turned it off.
pub fn is_an_end(was: &Value, is: &Value) -> bool {
    let is_over = was["working"] == true && is["told"] != true;
    let was_talked_over = was["told"] == true && is["active"] != true && was["title"] != is["title"];
    let is_deaf = was["hands_free"] == true && is["hands_free"] != true && is["ready"] != true;
    // The spending limit stops the task first and then the voice, with the same words.
    let is_said = |what: &str| !is[what].is_null() && was[what] != is[what];
    is["working"] != true && (is_over || was_talked_over || is_deaf && (is_said("detail") || is_said("lost")))
}

/// Where the app stops talking of itself in the detail, and it is what somebody has said: the person, or the model, which can speak of a computer.
fn said_from(screen: &Screen, text: &str, lang: Locale) -> usize {
    let lost = if text.starts_with(voice_lost()) { voice_lost().len() } else { 0 };
    let is = |en, es| screen.title == lang.text(en, es);
    // What has failed is told with one of the sentences of the app, or it is the model that says why it could not go on.
    let is_of_the_app = || OTHERS.iter().any(|(en, es)| text[lost..].trim_start().starts_with(if lang == Locale::En { en[0] } else { es[0] }));
    let is_all_said = is("Done", "Hecho") || is("Answer", "Respuesta") || is("Question", "Pregunta") || is("Failed", "Falló") && !is_of_the_app();
    if is_all_said || is_quoted(text) {
        return lost;
    }
    let replied = lang.text("The model replied:", "El modelo contestó:");
    text.find(replied).map_or(text.len(), |at| at + replied.len())
}

/// What the app shows of what happens. What was heard and what was answered go as they are.
pub fn shown(screen: &Screen, lang: Locale, key: &str) -> Value {
    let detail = screen.detail.as_deref().map(|text| {
        let (ours, said) = text.split_at(said_from(screen, text, lang));
        of_the_phone(ours, lang, key) + said
    });
    json!({
        "title": screen.title,
        "detail": detail,
        // Never what somebody has said: it can be read with the phone locked.
        "lost": screen.lost.as_deref().map(|text| of_the_phone(text, lang, key)),
        "tone": match screen.tone {
            Tone::Neutral => "neutral",
            Tone::Accent => "accent",
            Tone::Warning => "warning",
            Tone::Success => "success",
            Tone::Danger => "danger",
        },
        "face": screen.gate.word(),
        "hands_free": screen.hands_free,
        "active": screen.active,
        "working": is_at_work(screen),
        "told": screen.told,
        "ready": screen.detail.as_deref().is_some_and(|text| is_hint(text, lang, key)),
        "resumable": screen.resumable,
        "paused": screen.paused,
    })
}
