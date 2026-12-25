import Foundation

/// What goes back to the computer.
struct Answer {
    var status = 200
    var headers: [(name: String, value: String)] = []
    var type = "application/json"
    var body = Data()

    init(_ json: Json) {
        body = json.data
    }

    init(status: Int, headers: [(name: String, value: String)], type: String, body: Data) {
        (self.status, self.headers, self.type, self.body) = (status, headers, type, body)
    }

    init(_ refusal: Refusal) {
        self.init(.object([("error", .text(refusal.code)), ("message", .text(refusal.message))]))
        status = refusal.status
    }

    /// `isLast`: the connection is closed after it.
    func bytes(isLast: Bool) -> Data {
        var head = "HTTP/1.1 \(status) \(Answer.reasons[status] ?? "Error")\r\n"
        if !body.isEmpty { head += "Content-Type: \(type)\r\n" }
        // Also with a 304, which has none: who does not know that it has none does not stay waiting for it.
        head += "Content-Length: \(body.count)\r\n"
        for header in headers { head += "\(header.name): \(header.value)\r\n" }
        head += isLast ? "Connection: close\r\n\r\n" : "\r\n"
        return Data(head.utf8) + body
    }

    private static let reasons = [
        200: "OK", 304: "Not Modified", 400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found", 409: "Conflict",
        422: "Unprocessable Content", 423: "Locked", 500: "Internal Server Error", 503: "Service Unavailable", 504: "Gateway Timeout",
    ]
}

/// Why something is not done: its status, its code and words for a person.
struct Refusal: Error {
    let status: Int
    let code: String
    let message: String

    static func badRequest(_ why: String) -> Refusal { Refusal(status: 400, code: "bad_request", message: why) }
    static let noToken = Refusal(status: 401, code: "no_token", message: "the token is missing or is not the right one")
    static let fromAPage = Refusal(status: 403, code: "from_a_page", message: "web pages are not listened to")
    static let secureField = Refusal(status: 403, code: "secure_field", message: "a password or a passcode is only for the person")
    static let notFound = Refusal(status: 404, code: "not_found", message: "there is no such question")
    static let noApp = Refusal(status: 404, code: "no_app", message: "there is no app with that id")
    static func moved(_ why: String) -> Refusal { Refusal(status: 409, code: "moved", message: why) }
    static let badKey = Refusal(status: 422, code: "bad_key", message: "there is no such key")
    static let notSelected = Refusal(status: 422, code: "not_selected", message: "what is written there could not be selected")
    static let locked = Refusal(status: 423, code: "locked", message: "the phone is locked")
    static func failed(_ why: String) -> Refusal { Refusal(status: 500, code: "failed", message: why) }
    /// Another gesture has not finished. It is only seen if it goes on for too long.
    static let handsFull = Refusal(status: 500, code: "failed", message: "another gesture has not finished")
    static let busy = Refusal(status: 503, code: "busy", message: "too many connections are open")
    static let timeout = Refusal(status: 504, code: "timeout", message: "the phone did not answer in time")
}
