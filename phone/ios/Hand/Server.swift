import Foundation

/// The door of the hand: 127.0.0.1 and nothing else.
final class Server {
    private static let mostConnections = 16

    private let port: UInt16
    private let token: [UInt8]
    private let answer: (Request) -> Answer
    private let lock = NSLock()
    private var open: [Connection] = []

    init(port: UInt16, token: String, answer: @escaping (Request) -> Answer) {
        self.port = port
        self.token = Array(token.utf8)
        self.answer = answer
    }

    /// Listens from another thread. It fails if the port is taken.
    func start() throws {
        let listener = try listen()
        Server.thread { self.accept(on: listener) }
    }

    private func accept(on first: Int32) {
        var listener = first
        while true {
            let socket = Darwin.accept(listener, nil, nil)
            guard socket >= 0 else {
                let why = errno
                usleep(100_000)
                // iOS takes the socket away from an app that it had stopped: another one is made, for as long as it takes. The old one is let go
                // first, or it could still have the port.
                if [EBADF, EINVAL, ENOTSOCK, EOPNOTSUPP, ECONNABORTED].contains(why) {
                    if listener >= 0 { close(listener) }
                    listener = (try? listen()) ?? -1
                }
                continue
            }
            let connection = Connection(socket, token: token)
            guard admit(connection) else {
                connection.refuse(.busy, patience: 0.05)
                connection.end()
                continue
            }
            Server.thread {
                connection.serve(self.answer)
                self.lock.withLock { self.open.removeAll { $0 === connection } }
                connection.end()
            }
        }
    }

    /// Whether there is room for one more. Whoever has not shown the token gives its place up: any app of the phone can knock at this door,
    /// and it must not be able to keep out the one that has it.
    private func admit(_ connection: Connection) -> Bool {
        lock.withLock {
            if open.count >= Server.mostConnections {
                guard let stranger = open.firstIndex(where: { !$0.isKnown }) else { return false }
                open.remove(at: stranger).cut()
            }
            open.append(connection)
            return true
        }
    }

    private func listen() throws -> Int32 {
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        guard listener >= 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        var yes: Int32 = 1
        setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = port.bigEndian
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(listener, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        guard bound == 0, Darwin.listen(listener, 16) == 0 else {
            let why = POSIXError(.init(rawValue: errno) ?? .EIO)
            close(listener)
            throw why
        }
        return listener
    }

    /// Before the rest of the work of the phone: somebody waits for each answer.
    private static func thread(_ body: @escaping () -> Void) {
        let thread = Thread(block: body)
        thread.qualityOfService = .userInteractive
        thread.start()
    }
}
