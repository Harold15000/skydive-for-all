//! Why something was not done. `text` goes to the model, always in English; `user_text` is for the user, in the language
//! of the app.

use crate::locale::Locale;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rejection {
    StaleTarget,
    WindowChanged,
    FocusChanged,
    StreamStalled,
    DisplayChanged,
    OutOfBounds,
    OwnWindow,
    SecureField,
    BlockedApp,
    BlockedKey,
    Invalid,
    Superseded,
    InputFailed,
    PartialInput,
    UnknownTarget,
    Unavailable,
    ModelFailed,
    MaxTurns,
    NoProgress,
    Timeout,
    Cancelled,
    ListeningLost,
    Typing,
    /// The user put the whole app on hold, in its menu or its panel.
    AppPaused,
    SpeechLost,
    NoInstruction,
    CancelledByUser,
    Stuck,
    TakeoverEscape,
    TakeoverKey,
    TakeoverClick,
    TakeoverDrag,
    TakeoverScroll,
    TakeoverMove,
    /// The configuration money cap was spent.
    BudgetSpent,
    /// With `only_new_windows`, something on screen was not opened after the app: it was not sent.
    ForeignScreen,
    /// The session is blocked: what was typed would go to the lock screen (on Linux).
    SessionLocked,
    /// It is on a screen that the user does not let the app see (`screens`).
    HiddenScreen,
    /// None of the screens that the app may see is connected.
    NoScreen,
    /// What a `click_when` was for did not come up, or it cannot be sure that it is that.
    NotThere,
}

impl Rejection {
    pub fn code(self) -> &'static str {
        match self {
            Rejection::StaleTarget => "staleTarget",
            Rejection::WindowChanged => "windowChanged",
            Rejection::FocusChanged => "focusChanged",
            Rejection::StreamStalled => "streamStalled",
            Rejection::DisplayChanged => "displayChanged",
            Rejection::OutOfBounds => "outOfBounds",
            Rejection::OwnWindow => "ownWindow",
            Rejection::SecureField => "secureField",
            Rejection::BlockedApp => "blockedApp",
            Rejection::BlockedKey => "blockedKey",
            Rejection::Invalid => "invalid",
            Rejection::Superseded => "superseded",
            Rejection::InputFailed => "inputFailed",
            Rejection::PartialInput => "partialInput",
            Rejection::UnknownTarget => "unknownTarget",
            Rejection::Unavailable => "unavailable",
            Rejection::ModelFailed => "modelFailed",
            Rejection::MaxTurns => "maxTurns",
            Rejection::NoProgress => "noProgress",
            Rejection::Timeout => "timeout",
            Rejection::Cancelled => "cancelled",
            Rejection::ListeningLost => "listeningLost",
            Rejection::Typing => "typing",
            Rejection::AppPaused => "appPaused",
            Rejection::SpeechLost => "speechLost",
            Rejection::NoInstruction => "noInstruction",
            Rejection::CancelledByUser => "cancelledByUser",
            Rejection::Stuck => "stuck",
            Rejection::TakeoverEscape => "takeoverEscape",
            Rejection::TakeoverKey => "takeoverKey",
            Rejection::TakeoverClick => "takeoverClick",
            Rejection::TakeoverDrag => "takeoverDrag",
            Rejection::TakeoverScroll => "takeoverScroll",
            Rejection::TakeoverMove => "takeoverMove",
            Rejection::BudgetSpent => "budgetSpent",
            Rejection::ForeignScreen => "foreignScreen",
            Rejection::SessionLocked => "sessionLocked",
            Rejection::HiddenScreen => "hiddenScreen",
            Rejection::NoScreen => "noScreen",
            Rejection::NotThere => "notThere",
        }
    }

    pub fn is_takeover(self) -> bool {
        matches!(
            self,
            Rejection::TakeoverEscape
                | Rejection::TakeoverKey
                | Rejection::TakeoverClick
                | Rejection::TakeoverDrag
                | Rejection::TakeoverScroll
                | Rejection::TakeoverMove
        )
    }

    /// The task is only interrupted: it resumes when the user says so.
    pub fn is_pause(self) -> bool {
        self.is_takeover() || matches!(self, Rejection::Typing | Rejection::AppPaused | Rejection::SpeechLost)
    }

    pub fn is_stale(self) -> bool {
        matches!(
            self,
            Rejection::StaleTarget | Rejection::WindowChanged | Rejection::FocusChanged | Rejection::DisplayChanged
        )
    }

    /// For the model (and for the action book, which the model reads when resuming).
    pub fn text(self) -> &'static str {
        match self {
            Rejection::StaleTarget => "The target changed. Check the new screen.",
            Rejection::WindowChanged => "A different window is under the pointer.",
            Rejection::FocusChanged => "The focused field changed.",
            Rejection::StreamStalled => "A fresh screen image was not available.",
            Rejection::DisplayChanged => "The display changed.",
            Rejection::OutOfBounds => "The coordinates are outside the image.",
            Rejection::OwnWindow => concat!(app_name!(), " cannot control its own windows."),
            Rejection::SecureField => "The target is a password field.",
            Rejection::BlockedApp => "This application does not allow automated input.",
            Rejection::BlockedKey => "This shortcut is disabled.",
            Rejection::Invalid => "The command was invalid.",
            Rejection::Superseded => "A new instruction replaced this task.",
            Rejection::InputFailed => "The input could not be posted.",
            Rejection::PartialInput => "Only part of the input was sent. Check the result before retrying.",
            Rejection::UnknownTarget => "The target could not be verified.",
            Rejection::Unavailable => "This operation is unavailable.",
            Rejection::ModelFailed => "The model did not return a complete action.",
            Rejection::MaxTurns => "The task reached its turn limit.",
            Rejection::NoProgress => "The task made no progress.",
            Rejection::Timeout => "The request timed out.",
            Rejection::Cancelled => "The task was cancelled.",
            Rejection::TakeoverEscape
            | Rejection::TakeoverKey
            | Rejection::TakeoverClick
            | Rejection::TakeoverDrag
            | Rejection::TakeoverScroll
            | Rejection::TakeoverMove => "The user took control of the computer.",
            Rejection::Typing => "Paused while the user types.",
            Rejection::AppPaused => "The user paused the assistant.",
            Rejection::SpeechLost => "The user said something that could not be understood.",
            Rejection::NoInstruction => "There is no complete instruction.",
            Rejection::CancelledByUser => "The user asked to stop.",
            Rejection::Stuck => "The model could not go on.",
            Rejection::ListeningLost => "Watching for the user's mouse and keyboard stopped.",
            Rejection::BudgetSpent => "The spending limit was reached.",
            Rejection::ForeignScreen => "Something this test did not open is on screen, so the screen was not sent.",
            Rejection::SessionLocked => "The computer is locked, so nothing was clicked or typed.",
            Rejection::HiddenScreen => "The user does not let you see that screen.",
            Rejection::NoScreen => "None of the screens you may see is connected.",
            Rejection::NotThere => "What had to come up did not.",
        }
    }

    /// What the capsule says. Short and clear; a stop is never shown as a success.
    pub fn user_text(self, lang: Locale) -> &'static str {
        let (en, es) = match self {
            Rejection::StaleTarget => ("The target changed after the model looked.", "El objetivo cambió después de que el modelo mirara."),
            Rejection::WindowChanged => ("Another window is now under the target.", "Ahora hay otra ventana bajo el objetivo."),
            Rejection::FocusChanged => ("The keyboard focus moved.", "El foco del teclado se movió."),
            Rejection::StreamStalled => ("Screen capture stopped.", "La captura de pantalla se detuvo."),
            Rejection::DisplayChanged => ("The displays changed.", "Cambió la disposición de las pantallas."),
            Rejection::OutOfBounds => ("The target was off the screen.", "El objetivo estaba fuera de la pantalla."),
            Rejection::OwnWindow => (
                concat!("A window of ", app_name!(), " covers the target."),
                concat!("Una ventana de ", app_name!(), " tapa el objetivo."),
            ),
            Rejection::SecureField => ("Password fields are off limits.", "Los campos de contraseña están vetados."),
            Rejection::BlockedApp => ("This app is off limits.", "Esta app está vetada."),
            Rejection::BlockedKey => ("That shortcut is off limits.", "Ese atajo está vetado."),
            Rejection::Invalid => (
                concat!("The model sent a command that ", app_name!(), " could not read."),
                concat!("El modelo mandó una orden que ", app_name!(), " no pudo leer."),
            ),
            Rejection::Superseded => ("A new task replaced this one.", "Una tarea nueva sustituyó a esta."),
            Rejection::InputFailed => ("The system did not accept the input.", "El sistema no aceptó la entrada."),
            Rejection::PartialInput => ("Only part of the text was typed.", "Solo se escribió parte del texto."),
            Rejection::UnknownTarget => (
                concat!(app_name!(), " could not identify the target."),
                concat!(app_name!(), " no pudo identificar el objetivo."),
            ),
            Rejection::Unavailable => ("This is not available yet.", "Esto aún no está disponible."),
            Rejection::ModelFailed => ("The request to the model failed.", "Falló la petición al modelo."),
            Rejection::MaxTurns => (
                "Stopped: too many steps without finishing. You can allow more in Settings.",
                "Paré: demasiados pasos sin terminar. Puedes permitir más en Ajustes.",
            ),
            Rejection::NoProgress => ("No progress after several tries.", "Sin avances tras varios intentos."),
            Rejection::Timeout => ("Time ran out.", "Se agotó el tiempo."),
            Rejection::Cancelled => ("Cancelled.", "Cancelado."),
            Rejection::Typing => ("Waiting while you type.", "Esperando mientras escribes."),
            Rejection::AppPaused => (
                "The task was half way when you paused the app. Choose Resume to go on.",
                "La tarea quedó a medias al pausar la app. Elige Continuar para seguir.",
            ),
            Rejection::SpeechLost => ("I did not understand that. Say it again.", "No se entendió lo que dijiste. Dilo otra vez."),
            Rejection::NoInstruction => (
                "That was not a complete instruction, so nothing was done. Say it or type it again.",
                "No hay una instrucción completa, así que no se hizo nada. Dila o escríbela otra vez.",
            ),
            Rejection::CancelledByUser => ("You asked to stop. What was done stays done.", "Pediste parar. Lo hecho se queda."),
            Rejection::Stuck => ("The model could not go on.", "El modelo no pudo seguir."),
            Rejection::TakeoverEscape => ("You pressed Esc.", "Pulsaste Esc."),
            Rejection::TakeoverKey => ("You pressed a key.", "Pulsaste una tecla."),
            Rejection::TakeoverClick => ("You clicked.", "Hiciste clic."),
            Rejection::TakeoverDrag => ("You dragged the mouse.", "Arrastraste el ratón."),
            Rejection::TakeoverScroll => ("You scrolled.", "Usaste la rueda."),
            Rejection::TakeoverMove => ("You moved the mouse.", "Moviste el ratón."),
            Rejection::ListeningLost => (
                concat!(app_name!(), " can no longer see your mouse and keyboard. Restart it."),
                concat!(app_name!(), " ya no ve tu ratón ni tu teclado. Reinícialo."),
            ),
            Rejection::BudgetSpent => (
                "Spending limit reached. Raise it in Settings.",
                "Se llegó al tope de gasto. Súbelo en Ajustes.",
            ),
            Rejection::ForeignScreen => (
                "Stopped without sending the screen: it shows something this test did not open (only_new_windows).",
                "Paré sin mandar la pantalla: había algo que no abrió la prueba (only_new_windows).",
            ),
            Rejection::SessionLocked => (
                "Stopped: the computer is locked, and nothing is typed on the lock screen.",
                "Paré: el ordenador está bloqueado, y no escribo en la pantalla de bloqueo.",
            ),
            Rejection::HiddenScreen => (
                "That is on a screen I may not see. The settings say which ones I may.",
                "Eso está en una pantalla que no puedo ver. Se eligen en los ajustes.",
            ),
            Rejection::NoScreen => (
                "None of the screens I may see is connected. The settings say which ones.",
                "No está conectada ninguna de las pantallas que puedo ver. Se eligen en los ajustes.",
            ),
            Rejection::NotThere => ("What I expected did not come up.", "No ha salido lo que esperaba."),
        };
        lang.text(en, es)
    }
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for Rejection {}
