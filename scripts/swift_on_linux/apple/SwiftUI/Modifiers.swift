// Stands in for Apple's SwiftUI on Linux: the modifiers the app puts on views.
//
// Each gives `some View`, as Apple's do, so that two differently modified views are still two types.

extension View {
    // Text and colour
    public nonisolated func font(_ font: Font?) -> some View { StandIn() }
    public nonisolated func fontWeight(_ weight: Font.Weight?) -> some View { StandIn() }
    public nonisolated func tracking(_ tracking: CGFloat) -> some View { StandIn() }
    public nonisolated func monospacedDigit() -> some View { StandIn() }
    public nonisolated func foregroundStyle<Style: ShapeStyle>(_ style: Style) -> some View { StandIn() }
    public nonisolated func foregroundColor(_ color: Color?) -> some View { StandIn() }
    public nonisolated func tint(_ tint: Color?) -> some View { StandIn() }
    public nonisolated func lineLimit(_ number: Int?) -> some View { StandIn() }
    public nonisolated func lineLimit(_ limit: ClosedRange<Int>) -> some View { StandIn() }
    public nonisolated func multilineTextAlignment(_ alignment: TextAlignment) -> some View { StandIn() }
    public nonisolated func minimumScaleFactor(_ factor: CGFloat) -> some View { StandIn() }
    public nonisolated func truncationMode(_ mode: Text.TruncationMode) -> some View { StandIn() }
    public nonisolated func textSelection(_ selectability: TextSelectability) -> some View { StandIn() }

    // Size and place
    public nonisolated func frame(width: CGFloat? = nil, height: CGFloat? = nil, alignment: Alignment = .center) -> some View { StandIn() }
    public nonisolated func frame(
        minWidth: CGFloat? = nil, idealWidth: CGFloat? = nil, maxWidth: CGFloat? = nil, minHeight: CGFloat? = nil,
        idealHeight: CGFloat? = nil, maxHeight: CGFloat? = nil, alignment: Alignment = .center
    ) -> some View { StandIn() }
    public nonisolated func fixedSize() -> some View { StandIn() }
    public nonisolated func fixedSize(horizontal: Bool, vertical: Bool) -> some View { StandIn() }
    public nonisolated func padding(_ length: CGFloat) -> some View { StandIn() }
    public nonisolated func padding(_ edges: Edge.Set = .all, _ length: CGFloat? = nil) -> some View { StandIn() }
    public nonisolated func offset(x: CGFloat = 0, y: CGFloat = 0) -> some View { StandIn() }
    public nonisolated func scaleEffect(_ scale: CGFloat, anchor: UnitPoint = .center) -> some View { StandIn() }
    public nonisolated func ignoresSafeArea() -> some View { StandIn() }
    public nonisolated func alignmentGuide(_ guide: HorizontalAlignment, computeValue: @escaping (ViewDimensions) -> CGFloat) -> some View { StandIn() }
    public nonisolated func alignmentGuide(_ guide: VerticalAlignment, computeValue: @escaping (ViewDimensions) -> CGFloat) -> some View { StandIn() }
    public nonisolated func safeAreaInset<Content: View>(
        edge: VerticalEdge, alignment: HorizontalAlignment = .center, spacing: CGFloat? = nil, @ViewBuilder content: () -> Content
    ) -> some View { StandIn() }

    // Behind, over and around
    public nonisolated func background<Style: ShapeStyle>(_ style: Style) -> some View { StandIn() }
    public nonisolated func background<Style: ShapeStyle, Clip: Shape>(_ style: Style, in shape: Clip) -> some View { StandIn() }
    public nonisolated func background<Content: View>(alignment: Alignment = .center, @ViewBuilder content: () -> Content) -> some View { StandIn() }
    @_disfavoredOverload
    public nonisolated func background<Content: View>(_ view: Content, alignment: Alignment = .center) -> some View { StandIn() }
    public nonisolated func overlay<Content: View>(alignment: Alignment = .center, @ViewBuilder content: () -> Content) -> some View { StandIn() }
    @_disfavoredOverload
    public nonisolated func overlay<Content: View>(_ view: Content, alignment: Alignment = .center) -> some View { StandIn() }
    public nonisolated func clipShape<Clip: Shape>(_ shape: Clip) -> some View { StandIn() }
    public nonisolated func contentShape<Area: Shape>(_ shape: Area) -> some View { StandIn() }
    public nonisolated func cornerRadius(_ radius: CGFloat) -> some View { StandIn() }
    public nonisolated func shadow(color: Color = .black, radius: CGFloat, x: CGFloat = 0, y: CGFloat = 0) -> some View { StandIn() }
    public nonisolated func opacity(_ opacity: Double) -> some View { StandIn() }
    public nonisolated func hidden() -> some View { StandIn() }

    // Controls
    public nonisolated func buttonStyle<Style: ButtonStyle>(_ style: Style) -> some View { StandIn() }
    public nonisolated func buttonStyle(_ style: SystemButtonStyle) -> some View { StandIn() }
    public nonisolated func textFieldStyle(_ style: TextFieldStyle) -> some View { StandIn() }
    public nonisolated func pickerStyle(_ style: PickerStyle) -> some View { StandIn() }
    public nonisolated func toggleStyle(_ style: ToggleStyle) -> some View { StandIn() }
    public nonisolated func menuStyle(_ style: MenuStyle) -> some View { StandIn() }
    public nonisolated func labelStyle(_ style: LabelStyle) -> some View { StandIn() }
    public nonisolated func formStyle(_ style: FormStyle) -> some View { StandIn() }
    public nonisolated func menuIndicator(_ visibility: Visibility) -> some View { StandIn() }
    public nonisolated func controlSize(_ size: ControlSize) -> some View { StandIn() }
    public nonisolated func labelsHidden() -> some View { StandIn() }
    public nonisolated func disabled(_ disabled: Bool) -> some View { StandIn() }
    public nonisolated func tag<Value: Hashable>(_ tag: Value) -> some View { StandIn() }
    public nonisolated func tabItem<Label: View>(@ViewBuilder _ label: () -> Label) -> some View { StandIn() }
    public nonisolated func keyboardShortcut(_ key: KeyEquivalent, modifiers: EventModifiers = .command) -> some View { StandIn() }
    public nonisolated func keyboardShortcut(_ shortcut: KeyboardShortcut) -> some View { StandIn() }
    public nonisolated func help(_ text: LocalizedStringKey) -> some View { StandIn() }
    @_disfavoredOverload public nonisolated func help<Value: StringProtocol>(_ text: Value) -> some View { StandIn() }
    public nonisolated func contextMenu<Items: View>(@ViewBuilder menuItems: () -> Items) -> some View { StandIn() }

    // Accessibility
    public nonisolated func accessibilityLabel(_ label: LocalizedStringKey) -> some View { StandIn() }
    @_disfavoredOverload public nonisolated func accessibilityLabel<Value: StringProtocol>(_ label: Value) -> some View { StandIn() }
    public nonisolated func accessibilityHidden(_ hidden: Bool) -> some View { StandIn() }
    public nonisolated func accessibilityElement(children: AccessibilityChildBehavior = .ignore) -> some View { StandIn() }
    public nonisolated func accessibilityAddTraits(_ traits: AccessibilityTraits) -> some View { StandIn() }

    // Events and tasks. `onChange` is the macOS 13 form, whose closure takes the new value only.
    public nonisolated func onAppear(perform action: (() -> Void)? = nil) -> some View { StandIn() }
    public nonisolated func onDisappear(perform action: (() -> Void)? = nil) -> some View { StandIn() }
    public nonisolated func onChange<Value: Equatable>(of value: Value, perform action: @escaping (Value) -> Void) -> some View { StandIn() }
    public nonisolated func onHover(perform action: @escaping (Bool) -> Void) -> some View { StandIn() }
    public nonisolated func onTapGesture(count: Int = 1, perform action: @escaping () -> Void) -> some View { StandIn() }
    public nonisolated func onSubmit(_ action: @escaping () -> Void) -> some View { StandIn() }
    public nonisolated func onExitCommand(perform action: (() -> Void)?) -> some View { StandIn() }
    public nonisolated func onDrop(of types: [UTType], isTargeted: Binding<Bool>?, perform action: @escaping ([NSItemProvider]) -> Bool) -> some View { StandIn() }
    public nonisolated func gesture<Handled: Gesture>(_ gesture: Handled) -> some View { StandIn() }
    public nonisolated func simultaneousGesture<Handled: Gesture>(_ gesture: Handled) -> some View { StandIn() }
    public nonisolated func allowsHitTesting(_ enabled: Bool) -> some View { StandIn() }
    public nonisolated func focused(_ condition: FocusState<Bool>.Binding) -> some View { StandIn() }
    public nonisolated func task(priority: TaskPriority = .userInitiated, @_inheritActorContext _ action: @escaping @Sendable () async -> Void) -> some View { StandIn() }
    public nonisolated func task<ID: Equatable>(
        id: ID, priority: TaskPriority = .userInitiated, @_inheritActorContext _ action: @escaping @Sendable () async -> Void
    ) -> some View { StandIn() }

    // State, identity and movement
    public nonisolated func environmentObject<Object: ObservableObject>(_ object: Object) -> some View { StandIn() }
    public nonisolated func environment<Value>(_ path: WritableKeyPath<EnvironmentValues, Value>, _ value: Value) -> some View { StandIn() }
    public nonisolated func preferredColorScheme(_ scheme: ColorScheme?) -> some View { StandIn() }
    public nonisolated func id<ID: Hashable>(_ id: ID) -> some View { StandIn() }
    public nonisolated func animation<Value: Equatable>(_ animation: Animation?, value: Value) -> some View { StandIn() }
    public nonisolated func transition(_ transition: AnyTransition) -> some View { StandIn() }
    public nonisolated func contentTransition(_ transition: ContentTransition) -> some View { StandIn() }
    public nonisolated func matchedGeometryEffect<ID: Hashable>(id: ID, in namespace: Namespace.ID, isSource: Bool = true) -> some View { StandIn() }

    // Sheets, dialogs and alerts
    public nonisolated func sheet<Item: Identifiable, Content: View>(
        item: Binding<Item?>, onDismiss: (() -> Void)? = nil, @ViewBuilder content: @escaping (Item) -> Content
    ) -> some View { StandIn() }
    public nonisolated func sheet<Content: View>(
        isPresented: Binding<Bool>, onDismiss: (() -> Void)? = nil, @ViewBuilder content: @escaping () -> Content
    ) -> some View { StandIn() }
    public nonisolated func interactiveDismissDisabled(_ disabled: Bool = true) -> some View { StandIn() }
    public nonisolated func confirmationDialog<Actions: View, Message: View>(
        _ title: LocalizedStringKey, isPresented: Binding<Bool>, titleVisibility: Visibility = .automatic,
        @ViewBuilder actions: () -> Actions, @ViewBuilder message: () -> Message
    ) -> some View { StandIn() }
    @_disfavoredOverload
    public nonisolated func confirmationDialog<Title: StringProtocol, Actions: View, Message: View>(
        _ title: Title, isPresented: Binding<Bool>, titleVisibility: Visibility = .automatic,
        @ViewBuilder actions: () -> Actions, @ViewBuilder message: () -> Message
    ) -> some View { StandIn() }
    public nonisolated func confirmationDialog<Item, Actions: View, Message: View>(
        _ title: LocalizedStringKey, isPresented: Binding<Bool>, titleVisibility: Visibility = .automatic, presenting: Item?,
        @ViewBuilder actions: (Item) -> Actions, @ViewBuilder message: (Item) -> Message
    ) -> some View { StandIn() }
    @_disfavoredOverload
    public nonisolated func confirmationDialog<Title: StringProtocol, Item, Actions: View, Message: View>(
        _ title: Title, isPresented: Binding<Bool>, titleVisibility: Visibility = .automatic, presenting: Item?,
        @ViewBuilder actions: (Item) -> Actions, @ViewBuilder message: (Item) -> Message
    ) -> some View { StandIn() }
    public nonisolated func alert<Item, Actions: View, Message: View>(
        _ title: LocalizedStringKey, isPresented: Binding<Bool>, presenting: Item?,
        @ViewBuilder actions: (Item) -> Actions, @ViewBuilder message: (Item) -> Message
    ) -> some View { StandIn() }
}

extension View where Self: Equatable { public nonisolated func equatable() -> some View { StandIn() } }
