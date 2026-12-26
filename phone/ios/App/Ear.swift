/// Knows when somebody who holds no button has finished talking: by how loud they are, and by the words that have been understood. Its times are in
/// seconds since there is something to hear.
struct Ear {
    enum Heard {
        case more, all, nothing
    }

    /// How long nobody says anything at the end of what they had to say. In the middle of it people stop to think, for less than this.
    private static let pause = 1.5
    /// With noise around it is never quiet, and what says that they have finished is that there is not one word more.
    private static let wordless = 3.5
    /// How long they have to begin, and to say it all.
    private static let toBegin = 8.0
    private static let toEnd = 60.0
    /// How much louder than what is around somebody has to be, out of 1, and for how long, not to be a knock on the table.
    private static let louder = 0.15
    private static let isVoice = 0.2
    /// Until then it learns how loud what is around is. If they are talking already it does in the first gap between two words.
    private static let learns = 0.4

    private var around = 0.0
    private var spoken = 0.0
    private var loudAt = 0.0
    private var words: String?
    private var wordsAt = 0.0
    private var at = 0.0

    mutating func hear(_ level: Double, _ understood: String?, at now: Double) -> Heard {
        let since = now - at
        at = now
        // That it gets quieter is known at once, and that it gets louder, after some seconds.
        around = now < Ear.learns ? level : min(level, around + (level - around) * min(1, since / 10))
        if level > max(Ear.louder, around + Ear.louder) {
            spoken += since
            loudAt = now
        }
        if let understood, understood != words { (words, wordsAt) = (understood, now) }
        let isTalking = spoken >= Ear.isVoice
        guard isTalking || words != nil else { return now < Ear.toBegin ? .more : .nothing }
        let isQuiet = isTalking && now - loudAt >= Ear.pause && now - wordsAt >= Ear.pause / 2
        let isWordless = words != nil && now - wordsAt >= Ear.wordless
        return isQuiet || isWordless || now >= Ear.toEnd ? .all : .more
    }
}
