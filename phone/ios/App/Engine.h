// The door of the engine, which is written in Rust: src/ios/door.rs. All the texts are UTF-8, and what goes in them is JSON.

#ifndef SKYDIVE_ENGINE_H
#define SKYDIVE_ENGINE_H

#include <stdbool.h>
#include <stdint.h>

#pragma clang assume_nonnull begin

/// What the app does for the engine, from any of its threads.
typedef struct {
    /// It goes in each call, as it came.
    void *_Nullable context;
    /// There is something to show. It neither waits nor asks the engine for anything.
    void (*told)(void *_Nullable context, const char *what);
    /// The sound of the phone is for the engine, or no longer. 0: it is there. 1: the person does not allow it. Other: not now.
    int32_t (*microphone)(void *_Nullable context, bool on);
    /// Keeps the key of OpenAI for the next time.
    bool (*keep_key)(void *_Nullable context, const char *key);
} SkydiveHost;

/// Starts it, once: {"app", "name", "folder", "link", "language", "texts", "key"}. Null if it has started. Otherwise, why not.
char *_Nullable skydive_start(const char *how, SkydiveHost host);

/// Asks it for something: {"what": …}. {"wrong", "message"} if it could not be.
char *skydive_ask(const char *asked);

/// How loud the person is talking, from 0 to 1.
double skydive_level(void);

/// Gives back what one of the others has answered.
void skydive_free(char *_Nullable text);

#pragma clang assume_nonnull end

#endif
