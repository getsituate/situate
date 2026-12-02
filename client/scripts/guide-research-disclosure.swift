import ApplicationServices
import Foundation

guard CommandLine.arguments.count == 4, let pid = Int32(CommandLine.arguments[1]), pid > 1 else {
    exit(2)
}
let windowName = CommandLine.arguments[2]
let kind = CommandLine.arguments[3]
guard kind == "history" || kind == "search" else { exit(2) }
let app = AXUIElementCreateApplication(pid)
AXUIElementSetMessagingTimeout(app, 0.5)

func attribute(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
    var result: CFTypeRef?
    return AXUIElementCopyAttributeValue(element, key as CFString, &result) == .success
        ? result : nil
}

func children(_ element: AXUIElement) -> [AXUIElement] {
    attribute(element, kAXChildrenAttribute) as? [AXUIElement] ?? []
}

func hasLabel(_ element: AXUIElement) -> Bool {
    for key in [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute] {
        guard let label = attribute(element, key) as? String else { continue }
        if kind == "search" {
            if label == "Searched 1 source" { return true }
        } else if label == "Work history" || label == "Completed"
            || label.range(
                of: #"^(?:Worked for )?(?:less than 1 sec|(?:\d+ min )?\d+ sec)$"#,
                options: .regularExpression) != nil
        {
            return true
        }
    }
    return false
}

guard let windows = attribute(app, kAXWindowsAttribute) as? [AXUIElement] else { exit(1) }
let owned = windows.filter { (attribute($0, kAXTitleAttribute) as? String) == windowName }
guard owned.count == 1 else { exit(1) }
var pending = owned
var visited = Set<AXUIElement>()
var last: AXUIElement?
while let element = pending.popLast() {
    guard visited.insert(element).inserted else { continue }
    guard visited.count < 1024 else { exit(1) }
    let descendants = children(element)
    let role = attribute(element, kAXRoleAttribute) as? String
    if role == kAXButtonRole || (kind == "search" && role == kAXDisclosureTriangleRole),
        hasLabel(element) || descendants.contains(where: hasLabel)
    {
        last = element
    }
    pending.append(contentsOf: descendants.reversed())
}
guard let last, AXUIElementPerformAction(last, kAXPressAction as CFString) == .success else {
    exit(1)
}
print("expanded")
