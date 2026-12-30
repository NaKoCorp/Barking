/// A test that scans the sources and cannot read them fails: one that skips
/// would let through all that it forbids.
struct SourcesNotRead: Error, CustomStringConvertible {
    let message: String
    var description: String { message }
}
