# NakoCorp design

The rules for anyone designing a screen for NakoCorp: the site and blog, the Barking app and the Barking Cloud console. Values live in `tokens.json`, which this document names and never repeats, except where a value is the point. Code names, token names and file names are in code style; a colour is always named by its token.

NakoCorp builds open-source infrastructure that keeps working when the network does not. Its first product, Barking, is an end-to-end encrypted messenger with no phone number, no central server and relays anyone can run. The identity reads like a well-written terminal session under a night sky: Fira Code for headings and interface, one purple, a light theme (Paper) and a dark one (Ink), and, where people discover and learn, a sky of dots that pictures the network.

## Idea

Everything that shines is a dot on a fixed grid, like a lit departure board. A dot is off or lit; there is no glow, no blur and no gradient. The sky is the network, and each shape on it means one thing:

| Shape | Means |
|---|---|
| a single dim dot | a star: somewhere else on the network, nobody in particular |
| five lit dots in a plus | a relay |
| the same plus without its centre dot, in the dimmer colour | a relay that is down |
| nine lit dots in a 3 × 3 block | a person's phone |
| a run of lit dots between two shapes | the part of a route the message has travelled |
| a run of smaller, dimmer dots | the part of a route not travelled yet |
| a 2 × 2 block of the brightest dots on a route | the message itself, where it is now; in a scene about something else, the thing its key names (a link file, a copy of the contacts, a wake-up signal, a request) |
| the plus in the brightest dots, one more dot on each side | a relay that keeps a copy of the message, or of what the scene is about |
| the 3 × 3 block in the brightest dots, one more dot on each side | a phone that has received the message, or what the scene is about; its key says what |
| a closed rectangle of the brightest dots, at least 4 × 3 | a sealed message shown large; one per layout, in any scene |
| a rectangle outline of dimmer dots around relays | a provider and the machines it hosts; a hosted machine is a relay (the `your-network` scene only) |
| a 12 × 12 pictogram drawn in dots | the thing its word names; always labelled; at most three in a scene; never `relay` or `phone` |
| the same pictogram in smaller, dimmer dots | that thing absent, refused, broken or not open yet |

- The table is closed. A new meaning gets a line here before anyone draws it.
- Shapes differ by form, never by colour alone. Every shape in a scene is named in its description, and in its key where it has one.
- A state of a shape is not a shape of its own. A relay that is down loses its centre dot. The part of a route not travelled, a relay that is down and a dim pictogram are drawn in smaller, dimmer dots: `dot-ahead`, 60 % of the pitch wide where a lit dot is 76 %. A dim pictogram has no key entry of its own: the description says what it means.
- What holds the message shines: the relay or the phone takes the message's colour and grows by one dot on each side, in one step. The added dots carry the state, so it is never told by colour alone. Keep such a shape two cells from the edge of the layout and clear of its neighbours.
- There is no centre. A sky never shows a hub that every route passes through.
- Paper is the same board printed on paper: off dots in pale lavender, lit dots in ink purple. Nothing is inverted by hand: the two themes are two sets of values for the same tokens.

## Grades

Every screen has one grade. It says how much of the theme the screen carries.

| Grade | Where | What it carries |
|---|---|---|
| **3, Sky** | where people discover and learn | a sky scene as a major region of the screen, the mascot, route animations, dot pictograms |
| **2, Moment** | a state inside a working product: empty, error, success, waiting, locked | one tile: a small sky with the mascot in the pose that fits, one sentence, one action; in the app, what the table below gives. The rest of the screen is grade 1 |
| **1, Work** | where people read, write, pay and administer | the tokens, Fira Code for headings and interface, flat hairline components, pixel icons. No sky, no mascot, but in the app for the path sky of the message details, the data scenes, the data map and the live drawing of the network (below, and Scenes). The dotted hairline is allowed |

Where each grade goes, to be confirmed screen by screen on the site and the console; the app's screens are listed below:

| Product | Grade 3 | Grade 2 | Grade 1 |
|---|---|---|---|
| Site and blog | home, blog index, article covers, docs home, network map, sponsor | not found, no search result, redirect | article body, docs pages, legal, transparency ledger |
| Barking app | Welcome, the head of each onboarding step, one topic of the relay explainer | lock screen, empty Chats, Contacts and Invitations, open and erase failures, restore result | conversation, lists, settings, sheets; five of them with a small scene at the head |
| Console | sign-up, sign-in, verify, recover, invitation; choosing a plan | sections not released yet, payment return, not found | members, account, billing forms and documents |

**Grade 0, on purpose:** an ended subscription, cancellation, withdrawal, dunning, the legal pages, invoices and credit notes, emails, and every security warning. No sky and no mascot, whatever the product. The mascot never stands next to a threat, an amount of money or a legal step.

A sky is never wallpaper: text or a form never sits directly on dots.

### The app, screen by screen

| Screen | Grade | Sky | Blanche |
|---|---|---|---|
| Welcome | 3 | `route`, or `welcome-low` on a short screen | the one in `route` |
| Onboarding steps | 3, at the head | one small scene each | no |
| Relay explainer, the topic on how Barking judges a relay | 3, at the head | `relay-down` | no |
| Relay explainer, the other topics | 1 | none | no |
| Empty Chats, Contacts and Invitations | 2 | a tile, the `quiet` scene | `sleeping` |
| Restore result | 2, or 3 when contacts are found | `contacts-back` when they are found, else none | `attentive` while searching, `sitting` when there is no backup, `worried` when it cannot be read or reached; none when contacts are found |
| Data that cannot be opened or read, an erase not finished | 2 | none | `worried` |
| Lock screen, app switcher cover, the lock of the share extension | 2 | none | `locked` |
| Identity being prepared | 1 | none | no |
| Message details | 1, with the path sky | the path sky | no |
| Notifications | 1, a scene at the head | `wake-up`; none in a build without a wake-up relay, or when notifications are refused in iOS | no |
| Contacts backup, before it is turned on | 1, a scene at the head | `contacts-copy`; none while an erase is pending, an amber banner says so in its place, on linked devices too | no |
| Safety code, before it is compared | 1, a scene at the head | `same-code`; none once the contact is verified, or when the codes did not match | no |
| Media, in the settings | 1, a scene at the head | `media-direct`; none until the service is known | no |
| An invitation | 1, a scene at the head | `invitation`; none when a warning is shown | no |
| Transparency | 1, with a data map | the map of who sees what | no |
| Network | 1, with a live data drawing | the live drawing of the network | no |
| Everything else | 1 | none | no |

- A moment without a sky is Blanche alone on `surface`, above its title.
- A moment has a sentence and an action only where the screen has them to give: an empty Invitations screen has one line, a failed erase no sentence.
- The five data scenes say what happens to a person's data, on the screen where it happens. Each is small, shows its plates and no key, plays once per opening of the app (Motion), and is never beside a warning or a consent. It never says that something is done, compared or safe.
- The identity being prepared is a card above the list of chats, which may be empty under it: as a moment, it would put two Blanches on one screen.

## Colour

Two grounds, one brand hue.

- `purple`, `#6640AF`, is the only brand colour: primary buttons, links, eyebrows, the outgoing chat bubble, check marks, the current place in the docs. Hover and press is `accent-hover` (`purple-d` on Paper, `on-dark` on Ink, where `purple-d` fails). On Ink, text in purple is `purple-l`. `lilac` is the soft wash behind purple icons and tags.
- The grounds: `ink`, `#120E19`, is the Ink ground on every platform; Paper is `paper`, `#FBFAFC`, on the web and `phone-screen`, `#F7F5FA`, in the app. Build on the semantic tokens (`surface`, `surface-alt`, `surface-card`, `fg`, `fg-muted`, `fg-soft`, `border`, `accent`), which take their Paper or Ink value with the theme. Reach for the raw palette only for brand-fixed parts.
- Where the site and the app give one name two values (`surface` on Paper, `surface-alt` on Ink), the token file holds both, one per platform. The status green is `status-ok` on the web and `ok` in the app.
- On the site, Paper carries reading; Ink carries the hero, the navigation, the technical sections and the footer. Never put two Ink sections back to back.
- Each theme block declares its own colour scheme, so a subtree can be held in one theme: `data-theme="dark"` (or `"light"`) on an element sets the semantic tokens for everything inside. Phone mock-ups on the site stay Paper; code blocks stay dark.
- **Red means a threat or a destructive action, and nothing else.** `danger` is the only red. In the app, system red is banned in what the app draws; the destructive row of a context menu or a confirmation dialog keeps the red iOS draws itself. Never imitate it elsewhere.
- **Waiting and offline are amber** (`warn-fg` on `warn-bg`, edged with `warn-border`), said calmly with what is true (in the app: the message waits on the iPhone and can expire), never `danger`. Never "nothing is lost" nor "everything has gone out" about a message. Warnings read through `warn-bg`, `warn-border`, `warn-fg` and `warn-strong`.
- **Status is a glyph and a word, never colour alone.** In the app: reachable or verified is ● or ✓ in `status-ok`; waiting, offline or unreachable is ○ in amber; checking is ○ in `fg-soft`; threat or wrong is ✗ in `danger`.
- **Transport colours mean a path a message took**: `ble` Bluetooth LE, `wifi` Wi-Fi, `lora` LoRa, `net` internet relays. Never a general accent, never text on Paper. `net` is always shown with the ≋ glyph and the word: its purple is close to the brand.
- **Message path in the app:** each stop of a route is a disc with a white glyph, one colour in both themes: sender ✎ `pathSender`, relay ≋ `transportNet`, recipient ✓ `pathRecipient`, own devices ⇄ `pathOwnDevices`.
- Toggles use `toggle-on` in both themes, never `purple-l`. The third text tier on Ink is `on-dark-soft`; `on-dark-muted` is the second.
- Text reaches 4.5:1 on its ground in both themes. A few pairs ship below it and stay as they are; add no new use of them: `yes` on `white` (3.45:1), `plan-fg` on `caution-bg` (3.76:1), `done-fg` on `done-bg` (4.43:1), `term-comment` on `term-bg` (3.54:1), `soft` on `ink` (3.37:1), `white` on `avatar-coral` (2.68:1). The token file lists them as known gaps, with these figures.
- No radial glow, no gradient fill, no coloured shadow. Dots replace glow.

### Dots

A sky sits on `surface` and on nothing else. Every dot colour that carries meaning reaches 3:1 against `surface` on both platforms; `dot-off` stays under 1.4:1, so the field stays quiet; `dot-ahead` is always dimmer than `dot-route`. The specimen shows every figure.

| Token | Paper | Ink | Use |
|---|---|---|---|
| `dot-off` | `#E4DDF0` | `#2A2236` | an off dot. Decorative |
| `dot-star` | `#B9A6E0` | `#ABA0C2` | a star. Decorative |
| `dot-ahead` | `#8F79C2` | `#74649A` | the untravelled part of a route; a relay that is down; a provider's outline |
| `dot-route` | `#6640AF` | `#9B6BE0` | a travelled route; a person's phone |
| `dot-node` | `#4E3189` | `#F2EFF7` | a relay; a dot pictogram |
| `dot-lit` | `#1B1720` | `#FFFFFF` | the message; a relay that keeps it; a phone that has received it; a sealed message; a star while it twinkles |

**Transports as dots.** A scene is either plain (every route in `dot-route`) or about transports (every route in its transport's colour, and every route carrying the transport's name as a word). Never a mix. Dots have their own transport colours, which reach 3:1 on Paper:

| Token | Paper | Ink |
|---|---|---|
| `dot-ble` | `#2F86DB` | `#5AB0FF` |
| `dot-wifi` | `#1F9D68` | `#3DDC97` |
| `dot-lora` | `#A88208` | `#F2C94C` |
| `dot-net` | `#9B6BE0` | `#C59BFF` |

### Control outline

A field or control whose outline is the only thing that shows where it is uses `border-control` (Paper `#887F97`, Ink `#766C88`), which reaches 3:1 on every ground a field sits on. `border` and `border-strong` are for separators and cards: under 3:1, so a label or a number always carries the affordance where they are used.

### Mascot colours

These belong to the mascot and appear nowhere else. Pink is never an interface colour.

| Token | Paper | Ink |
|---|---|---|
| `mascot-fur` | `#FFFFFF` | `#FFFFFF` |
| `mascot-shade` | `#E4DDF0` | `#D8D0E6` |
| `mascot-line` | `#4E3189` | `#7C55C9` |
| `mascot-ink` (eyes, nose, mouth) | `#1B1720` | `#1B1720` |
| `mascot-ear` | `#F4B0C8` | `#F4B0C8` |
| `mascot-blush` | `#F8C4D4` | `#F8C4D4` |
| `mascot-tongue` | `#F082A0` | `#F082A0` |

## Type

- **Fira Code** 400, 500 and 600 for headings, buttons, labels, menus, tags, eyebrows, code and every figure (tabular digits). Headings are 600.
- **The system sans** for anything read as a paragraph: article and docs prose, chat messages, form help, legal text.
- Fira Code is always served from the product's own files, never from a font host.
- Text is never drawn in dots, and there is no pixel typeface.
- **Roles.** The app has nine: `title`, `nav-title`, `section-label`, `body`, `body-large`, `body-small`, `meta`, `tag`, `button`, each relative to a Dynamic Type text style. The site has fourteen sizes (`--size-*`), among them `display-hero`, `display-cta`, the `heading-*` sizes, `eyebrow`, `lead`, `reading`, `code`. Pairs that mean the same thing: `body` and `body`, `body-small` and `body-sm`, `meta` and `caption`, `tag` and `tag`. The console maps its headings, buttons, labels, table headers and amounts to these roles. Invent no size.
- Figures have no role of their own: an amount or a counter takes the role of the text around it, in Fira Code with tabular digits.
- Fira Code is wide. Buttons, tags and table cells wrap; none truncates or has a fixed width or height. In the app every role scales with Dynamic Type.
- Only display sizes are tightened (`display-hero` most, the section, CTA and feature headings a little); card headings and anything smaller keep normal tracking. Prose is generous (line height about 1.65) and capped at 70 characters; display is tight.
- An emphasised word in a hero heading is not italic: it is coloured `purple-l`, upright.
- **Section labels** are Fira Code 13/500 in `fg-muted`, sentence case, never uppercase and tracked. The eyebrow (`// …`, in `accent`) is the only kicker.
- **App navigation titles** are native, in Fira Code, scaled with the text size and capped. A screen with its own headline keeps a short inline title, never an empty one. Inline titles fit at the largest accessibility size in French.

## Shape and the dot grid

- **The pitch is the spacing unit.** The default pitch is 4 px (4 pt in the app), the base of the spacing scale (4, 8, 12, 16, 20, 24, 32). A sky lines up with the layout around it. A hero at least 1080 px wide may use a pitch of 6. No other pitch.
- **Dot sizes**, as a share of the pitch: 60 % for off dots, stars and `dot-ahead`; 76 % for everything lit. Dots are round. The message is told apart by its form (a 2 × 2 block), never by a larger dot.
- **A sky is a region, never a background for text.** Any label on a sky sits on a plate in `surface`, as real text in the `meta` role. A sky has an edge: it ends on a row of dots, not a fade.
- **The field fills, the composition keeps its size.** Off dots and stars fill the region whatever its size. The composition (shapes, routes, mascot) is drawn at the pitch and anchored in the region, never stretched or shrunk. A wide screen shows more sky, not bigger dots.
- **Space.** Every margin, padding and gap sits on the 4 px grid (2 px only for nudges inside small controls). On the site, content sits in `wrap` with a `gutter`; sections breathe with `section-y` and `section-head`; stacked blocks are separated by `stack`, inline parts by `inline`; cards sit in even grids with `grid-gap` and `card-pad`. In the app: `space-1` to `space-4`, `gutter-ios` for the screen gutter, `section-gap` above a section label, `danger-gap` above a danger zone.
- **Corners step up with size:** `radius-tag`, `radius-btn`, `radius-tile`, `radius-chip` and `radius-field`, `radius-card`, `radius-panel`; `radius-pill` for pills. Nothing else.
- **Borders, not shadows.** Buttons, cards and fields are flat with a 1 px border. A shadow is kept only for an object that floats above a scene (a chip over the hero, the terminal window). A phone mock-up sits in the device frame, with no shadow (Components).
- **Coloured edges** are few: a transport card's 3 px top border in its transport colour, a relay fact's 2 px `purple` left rule, and in the app the 3 pt bar of a reply's quote. Nothing else has a coloured edge.
- **The only gradient** is the logo tile's tone shift, from `logo-tile-top` to `purple-d`: one hue, two shades.
- **The dotted hairline means *not settled yet*:** planned, pending, in transit, not released. A solid hairline means settled; in the app's delivery timeline the line is solid where the message went and dashed ahead. Uses: a planned feature, a section not released yet, a step still in transit, a drop zone. It is never the only sign: the state is also a word, exposed to assistive technology. Never on a button or a field. A drop zone always comes with a button that opens the file picker. On the web it is a real dotted border, so it survives forced colours. Its colour is `border-control`, and the solid hairline it is set against is `border-strong`: a 1 px dotted line in `border-strong` nearly vanishes.
- **Dashed lines in a diagram** mean a path a message could take.

## Scenes

A scene is one sky that shows something. It is data (a small JSON file), not a drawing; the web and the app render the same file.

- **Coordinates are dot cells.** A route is drawn cell by cell between its stops; it may pass through relays and through the sealed block, which any scene may hold, one per layout.
- **A scene tells what the network does.** Over the internet, a phone leaves a copy of each message at three relays at once; each keeps it; the recipient's phone fetches it from any of them. No relay hands a message on to another towards its recipient. In a scene file, each copy is a route marked `deposit` that ends at a relay; the last part is a plain route from one of those relays to the phone. A scene whose subject is something else (one relay, a receipt, the four transports) may show a single relay, but never a chain of relays that ends at a recipient. Relays that pass a message along belong to the mesh (Bluetooth, Wi-Fi, LoRa) alone. Check a new story against the network page of the Barking documentation before drawing it.
- **A pictogram is a shape.** A layout may place up to three of the set's pictograms (never `relay` or `phone`, which the sky draws as its own shapes), each drawn dot for dot in its 12 × 12 box in the relay's colour. It has a label, and its word is in the key. A route may start at it, end at it or pass through it: the route stops one cell short of its box, with no hold. Stars, routes, plates, the message and the mascot keep clear of the whole box.
- **A pictogram is lit or dim,** as a relay is up or down. Lit, it is the thing its word names; dim (the smaller dots in the dimmer colour of a relay that is down), it is that thing absent, refused, broken or not open yet. The layout gives its state at the start (`dim`, the same in both layouts); an event of the timeline changes it (`dim` or `light`, beside a relay's `down`), one change at an instant, never one that leaves it as it was, never at 0 ms (the layout says how it starts), always within the story. The still shows its final state. Its key entry names it in both states.
- **Stars come from the scene's seed and the cell,** not from a list, so the field extends as far as the region does and renders the same everywhere. A star never falls on a shape, a route, a plate or the mascot.
- **Two layouts.** `compact` is required and at most 72 cells wide (288 px at a pitch of 4, which fits a 320 px screen with its gutters). `wide` is optional. Same things, same ids, other places. The layout follows the width of the region. A sky never makes a page scroll sideways.
- **No text in the drawing.** Words are real text of the page, in one of two places: on a plate over the sky (`surface` ground, the `meta` role, growing with its text, never clipped or scaled down), or in the key under the sky (one line per kind of shape: a sample of the shape and its word). Every scene that draws a shape has a key, but for the app's (next rule); `quiet`, stars and the mascot only, has none.
- **Plates and no key, in the app.** The scene of Welcome or of an onboarding step, and a data scene, show their plates and no key: the text under it says what happens, and the description names every shape. The relay explainer and the path sky keep their key.
- **When room is short,** the plates give way to the key alone; a scene without a key goes whole, and the text under it stays; the app's Welcome first takes its lower scene, `welcome-low`. The region is measured in the text's own unit, so enlarging the text counts as narrowing the region.
- **Every scene has a title and a description** in English and in French. The description names every labelled thing, each transport when the scene shows transports, and where the message is. A scene is understood from its still and its description alone.
- **A scene is never interactive:** nothing drawn in it is a target, nothing appears on hover. Its Pause control is a button of the page (Motion).
- **A scene follows the theme** on the web, including a manual switch. Resolved Paper and Ink files exist for use outside a page.
- **A still** is a scene's final picture as an image file, one in Paper and one in Ink: its `compact` layout cropped to the composition, without plates and without key, for a thumbnail or a share image. It is shown at half its size, at its own size, or at twice or three times it, and at no other size, so that Blanche inside it is at 1×, 2×, 4× or 6×: a page gives it the room. A cover's still is 288 × 164 at its own size and 144 × 82 at half. It is decoration (`alt=""`): it may sit inside a link whose name is the link's text, and it is only used beside a link to the page that holds the live scene, or where the words around it say everything it shows. A live scene never sits inside a link.
- **A data map is not a scene:** a map or chart of real data (the site's network map) may be drawn as dots on the grid with the dot tokens, but it tells no story, has no plates and never carries the mascot; its words and its table are the page's own text. In the app, the map of who sees what is one: its points are buttons of the page, laid over the drawing, each at least 44 × 44 pt, with its word and whether it is selected. Only a point the person can turn off has a state (on, off, unavailable): "off" or "unavailable" stands beside its word, or under it where the line is too short, and "on" is said by VoiceOver alone. Touching a point lights it and shows its card under the map at once; its links light 200 ms later, or at once under reduced motion. A point that is off is dim, its links are not drawn, and its word says so; a state that could not be read is "unavailable", never "off". The drawing itself is hidden from assistive technology, and at accessibility text sizes, or where the words do not fit, the cards of all the points replace it.

The scenes:

| Scene | Shows |
|---|---|
| `route` | a message left at three relays at once, then fetched from one by a contact |
| `no-centre` | many relays and people, two messages kept by relays of their own, no hub |
| `relay-down` | one of three relays goes off, the message arrives from another |
| `sealed` | the message as a sealed block; relays keep it without opening it |
| `transports` | four routes in the four transport colours, each with its name |
| `your-network` | three machines at two providers, each keeping the message, members around them |
| `quiet` | a calm sky and the mascot, for empty states |
| `first-key` | the app's first step: an iPhone, then its key beside it; the relays around take no part |
| `words` | the key, then the sheet of paper with its 24 words |
| `words-checked` | the sheet, then a check mark: the copy to check |
| `key-again` | the sheet, then the key, beside the iPhone that takes the words |
| `locked-key` | the key, then a padlock: the lock the iPhone can put on it |
| `second-device` | the sealed link file goes from one iPhone to the other; the relays around take no part |
| `contacts-back` | an iPhone asks several relays for the sealed copy of the contacts and fetches it, then the contacts light |
| `welcome-low` | the story of `route` on 17 rows, without the mascot, for a short screen |
| `wake-up` | a signal without content goes from a relay to the wake-up relay, to Apple, to the iPhone, which then fetches the message itself |
| `contacts-copy` | an iPhone leaves a sealed copy of the contacts with five relays, the most a copy goes to |
| `same-code` | two iPhones and the safety code each shows, to compare; nothing says they match |
| `media-direct` | the iPhone asks the media service directly; the relays around take no part |
| `invitation` | a sealed invitation arrives through a relay; any messages stay dim until the person accepts |

The app uses the last thirteen, `route`, `relay-down` and `quiet`. Each of these holds a third text beside the English and the French, `fr-tu`: the site says « vous », the app « tu ». It is under the rules of the other two. A scene of a step shows what the step is for, never that it is done, and never a word of the recovery phrase. A data scene shows only what is true: check it against the app's public documentation before drawing it, and never draw a picture more reassuring than the facts.

### The path sky

The app's message details show the path one real message took, as a sky above the written delivery. It is drawn like a scene, from what the phone recorded, not from a scene file.

- **It draws only what the phone knows.** What is unknown is not drawn: never a dim path, never a relay lit by guess, never an arrival without a receipt.
- **Its size** is 72 cells wide and 29 rows high, on `surface`.
- **Its places:** for a message sent, this iPhone on the left, the relays in the middle with their identifiers, the contact on the right. For a message received, the contact on the left, me on the right.
- **Its shapes** are those of the table in Idea. A lit path is a travelled route in `dot-route`; a relay or a phone that shines has the message; a plain one says nothing about it.

| What the phone knows | The sky |
|---|---|
| sealed, not deposited | this iPhone and the contact; no relay, no path |
| on named relays, within its lifetime | a lit path to each of them; each shines, as a relay that keeps the message |
| on named relays, past its lifetime, no verdict yet | paths lit, relays plain: the phone cannot say they still keep it |
| deposited, relay not recorded | this iPhone and the contact; no relay, no path; the sentence "Relay not recorded" |
| received by at least one of the contact's devices | the contact shines; relays plain, their paths lit; no path from a relay to the contact |
| rescued | paths lit, relays plain, since the relay of the rescue copy is not recorded; the contact shines only if a receipt came |
| not delivered, had been deposited | paths lit, relays plain, contact plain |
| not delivered, never deposited | as sealed |
| received by me | the relays it was fetched from, each with a lit path to me; me shining; no path from the contact |
| sent from another of my devices, an album still being prepared, path not recorded, or still loading | no sky |

- **A line under the sky says what is missing.** When the contact shines: "Your iPhone does not know which relay it was picked up from." « Ton iPhone ne sait pas auprès de quel relais il a été récupéré. » When the message was received by me: "Your iPhone does not know which relays {name} used." « Ton iPhone ne sait pas quels relais {name} a utilisés. »
- **At most three relays,** each drawn once, in the order of the written steps. With more, a line says how many others are in the list below.
- **It plays once** when the sheet opens. If the state changes while the sheet is open, its lifetime ending included, the new state shows in one step.
- **It is one image** for assistive technology, described in one or two sentences from the same facts. Its key names each kind of shape drawn. It is not interactive and never carries the mascot.
- **The written steps stay complete below it.** At accessibility text sizes the sky is not drawn, and they say everything it shows.

### The live drawing of the network

The app's Network page opens on a drawing of live data: this iPhone, the relays it uses and what waits to leave. It is drawn on the grid from what the page already reads, not from a scene file, and it tells no story. It is 72 cells wide and 33 rows high.

A relay is a star whose shape says how reliable it has been. The same star stands beside the relay's name in the list, with the word:

| Reliability | Star |
|---|---|
| good | thirteen dots, a full diamond |
| fair | five dots, a plus |
| new | four dots around a hole |
| weak | three dots in a line |
| avoided | five dimmer dots in a diagonal cross, with no path to it |

- **Here the shape of a relay is its reliability,** and nothing else: the plus without its centre is a new relay in this drawing, a relay that is down in a scene. The five differ by form, never by colour alone, and the word beside the star in the list says which it is.
- **At most four relays,** in the list's order, each with its name; "+ N others" counts the rest.
- **A lit path** means "the network answered at the last sync", not "this relay answered": the paths and the stars are lit together, or dim together, and dim before the first sync.
- **One 2 × 2 block for each packet waiting** beside the iPhone, bright for the person's messages, smaller and dimmer for the sync's; fifteen at most, then "+ N".
- **It draws only what the phone knows:** never how many messages a relay holds, nor which relay took which packet. While the relays are loading or cannot be read, it draws none and the page says so.
- **It moves only while a sync runs:** light runs along the paths and stops with it. When a packet no longer waits, its block goes out, once: it left, expired or was cancelled, so a block that goes never means "delivered". Under reduced motion or in Low Power Mode, nothing runs and changes show at once.
- **It is one image** for assistive technology, with a sentence that says what it shows. It takes no touch: relays are opened from the list. It never carries the mascot, and at accessibility text sizes it is not drawn.

## Covers

A cover is the scene of one article of the blog. It is an ordinary scene, in the same format, under every rule of Scenes; these rules come on top. How to write one and draw it into the site is in the README of the foundation (`design/README.md` where the foundation is kept), which is also where the tool is run from.

- **One scene per article,** named by the article's `translationKey` and shared by its two languages. It shows the article's single idea with the sky's shapes and at most three pictograms. Its title is that idea in a few words; its description says it in one sentence and names every labelled thing.
- **Its size:** the `compact` layout is required and exactly 72 cells wide and 41 rows high, the size of the site's opening scene, so that every cover's still is 288 × 164; `wide` is optional.
- **Live at the head of its article.** Under the article's title, the cover is a figure with a name, plates, a key and a Pause control: the head of the page is grade 3, its body grade 1. The eyebrow, the title and the date are real text outside the figure. The blog index shows its latest article the same way. A live cover never sits inside a link: where an article's card is a link, the link covers its text only.
- **A still everywhere else an article is listed:** the cover's still, inside the article's link, with `alt=""`, so that the link's name is its text; the Paper or Ink still follows the page's theme. A still keeps Blanche where its cover has her, also in a list of articles: it is the cover's own picture (Mascot, "Where").

What makes a good cover:

- **One idea,** the one a reader would give if asked what the article says. A cover that seems to need more than a scene can draw holds two ideas.
- **Relays, phones, routes and messages first;** a pictogram only for a thing the sky has no shape for.
- **No word in the drawing,** as in every scene: hexadecimal strings, commands, IP addresses and file names go to a plate, the key or the article itself.
- **Blanche only on covers that welcome,** such as the first message or why Barking exists; never on a cover about an attack, a failure or a refusal.
- **The story ends on the picture that states the idea,** since the still is that picture: a thumbnail shows what the last step of the story shows.
- **A dim pictogram has no entry of its own in the key.** The key's sample of a pictogram is its 12 px pixel drawing, which could tell dim from lit by colour alone, so the pictogram has one entry, its word, and the cover's description says what the dim one means.
- **A route leaves a pictogram on a side where the edge of its box is empty,** not along a row of its lit cells. The renderer keeps one empty cell between a route and the box, and beside lit cells that gap is hard to see at 320 px on Paper.

## Mascot

The mascot is a samoyed called Blanche. Copy, descriptions and alternative texts say Blanche; the first mention on a page may add "the samoyed". Files, classes and tokens keep the word “mascot”.

- **The reference:** sitting in three-quarter view, face to the front, happy squint, pink ears and cheeks, plumed tail, on a grid of 32 × 29 pixels. Every pose takes the face of the reference.
- **Poses:** `sitting` (the reference, with a blink frame and a tail frame), `attentive` (eyes open), `standing` (in profile, for walking and carrying), `sleeping` (lying down, for empty and idle), `worried` (for errors), `locked` (with a padlock, for the lock screen).
- **A solid sprite, not dots.** It keeps its colours and its expression at small sizes. One mascot pixel is half a pitch: on a pitch of 4 the sprite is drawn at 2 px per pixel and its edges fall on the dot grid.
- **Sizes:** whole multiples only, 1× (32 px wide), 2×, 3×, 4×, 6×; in the app, 64 pt wide in a moment and 128 pt on the lock screen. Never scaled by a fraction, never smoothed (on the web, `image-rendering: pixelated`). It does not grow with the text size. In a scene one mascot pixel is half a pitch, so Blanche is 64 px wide at the pitch of 4 and 96 px wide in the hero region, at the pitch of 6: small beside the sky and the message, which are the subject; the mascot watches.
- **Where:** grade 3 and grade 2 only, one per screen, counted among the screen's live scenes and placed sprites: a still that shows her is a picture of a scene and is not counted. She is never placed in a list, a form or a table as an item or an ornament of her own; never at grade 0. In an error it is `worried` and the text says plainly what happened: the mascot never replaces the message and is never the only sign of a state.
- **It is the first thing to go.** When room is short (a narrow region, a very large text size) the mascot goes, then the sky. The sentence and the action always stay.
- **For assistive technology** it is decoration and is hidden; the sentence beside it carries the state. The exception is the app's lock: where no title beside her says it, as in the app switcher, she carries the label "Barking is locked".
- **The marks stay as they are:** the app icon and the NakoCorp logo. The app's lock screen shows Blanche, `locked`.

## Pictograms and icons

- **Icons are pixel icons, on every screen.** Navigation, toolbars and buttons of the site, the console and the app take their icons from the pictogram set, drawn solid: one grid cell is one square pixel. Whole multiples only: 12, 24 or 36 px on the web (24 px in navigation and toolbars, 12 px only inline with small text, 36 px for a large action); 24 pt in the app, or 12 pt inline with small text. Nothing in between and never smoothed: crisp edges in SVG, no interpolation where a PNG is drawn. An icon is in the colour of the text beside it, which already reaches 4.5:1; in forced colours it takes the system's text colour with its word. At 200 % text it keeps its size, like the mascot, and the layout around it does not break.
- **One bar never mixes** pixel icons with native ones, or with a glyph standing in for an icon. Native icons stay only where the platform draws the control itself: the app's back chevron, system sheets, search field and the check mark of a native picker, a browser's own form controls. The Apple logo stays where the text names Apple. A select's arrow is no such control: it is our `chevron`, on the browser's own select.
- **An icon is never the only sign.** In navigation it sits beside its word, and beside its word it is decoration, hidden from assistive technology. A control that shows an icon alone is allowed where the platform's habit is an icon alone (a toolbar): it carries an accessible name and keeps the target sizes (at least 24 px on the web, 44 px under a coarse pointer; 44 pt in the app). `check` and `warning` are never the only sign of a status. Grade 0 takes no icon beyond the product's own navigation.
- **One set, two drawings.** Every pictogram is a 12 × 12 grid, stored as a text grid like the mascot. The dot drawing (one dot per cell, in `dot-node`) is for grade 3 and grade 2: feature lists, plan cards, empty states. The pixel drawing is the icon. The set has eighty-one: relay, phone, key, padlock, sealed message, shield, Bluetooth, Wi-Fi, LoRa, internet, people, machine, invoice, clock, check, warning; for navigation, search, inbox, directory, groups, log, network and device; for the site's header, footer and home page, `eye`, `heart`, `code`, `menu`, `chevron` (pointing down), `arrow` (pointing right), `copy`, `theme` (a disc half lit, for the theme switch) and `cross` (a diagonal cross, for close); mostly for the blog's covers, `terminal`, `bell`, `signal` (four bars rising) and `mailbox` (a letterbox on a post); and forty-five for the app. Its actions: `plus`, `trash`, `share` (an arrow leaving a tray upwards), `download` (an arrow down onto a line), `external` (an arrow leaving a frame), `reply`, `refresh`, `pencil`, `paste` (a clipboard), `print`, `person-add`. Its media: `photo`, `camera`, `video`, `play`, `pause`, `stop`, `mic`, `speaker`, `speaker-off`, `wave` (a voice message). Its things: `words` (a written sheet, also the icon of a file or a document), `archive`, `table`, `card` (a contact card), `qr`, `chat`, `person`, `hand`, `smile`, `flag`, `star`, `bolt`, `sun`, `moon`, `gear`, `lifebuoy`, `info`, `hourglass`. Its states, each differing from its pair by form: `check-double` beside `check`, `eye-off` beside `eye`, `radio` and `radio-on`, `box` and `box-on`. `relay` and `phone` are the sky's own shapes and keep them: beside a word in a menu the plus reads "add" and the block reads "stop", so a navigation entry about the network takes `network`, one about devices takes `device`, and neither `relay` nor `phone` is ever the icon of a control: a control that adds takes `plus`, one that stops takes `stop`, both larger. A product that needs an icon the set lacks draws it on the same grid and adds it to the set first: no icon is drawn in a consumer.
- **An arrow or a chevron that points elsewhere** is the same drawing turned by quarter turns, never a new one.
- **Delivery states in the app** are pixel icons, 12 pt: `clock` waiting, `check` on the network, `check-double` received, `lifebuoy` rescued, `warning` not delivered. Each keeps its own shape and its word.
- **Emoji are never icons.** They appear only as content people write (a message, a reaction) and on README headings. A control that invites an emoji shows an icon, never an emoji.
- **Status glyphs** echo the command line: ✓ done or verified, ✓✓ delivered (an icon in the app), ✗ threat or no, ● and ○ shipped and pending, ⧗ queued, ↑ send, ≋ internet relay, · as a separator ("LoRa · 2 hops"). Each comes with its word.
- **The NakoCorp mark** is a single-ink drawing in `logo-ink`. On Ink it is always white inside the logo tile (a `radius-card` square with the tile's gradient). Never recolour it; never place the purple mark directly on Ink.
- **The coq** is the small French-origin mark, 16 to 64 px, always beside the words "Projet français" or "Made in France". Light body on Paper, dark body on Ink. It never replaces the NakoCorp mark or sits in the logo tile.
- **Barking has no logotype:** it is set as text in Fira Code 600, followed by "by NakoCorp".

## Motion

Motion explains. Every animation stops by itself, and its still says the same thing.

| Name | What happens | Explains |
|---|---|---|
| `light-up` | a route's dots light one after another from sender to receiver, the message leading | a message travels, step by step |
| `deposit` | copies of the message leave together; each goes into its relay, which lights and shines | several relays keep the message |
| `hop` | the message holds at a relay on its way before going on | a relay stores and forwards |
| `fail-over` | a relay goes down (its plus loses its centre and dims) and the path to it dims; the message arrives by another | no single point of failure |
| `twinkle` | a few stars switch between dim and lit | the network is alive around you |
| `blink`, `wag` | two-frame changes of the mascot | it is a character, not a logo |

- **Steps, not fades.** A dot changes colour and size in one step: no blur, no glow, no opacity ramp. A pictogram dims or lights in one step, all its dots at once, at its event's time. 40 ms per dot, 120 ms hold at a relay; a route never takes more than 1.6 s (a long route steps faster).
- **One telling, a rest, then again.** A scene tells its story (its routes, its message, its events) within 4.5 s, then rests on its final picture. One cycle lasts 10 s. On the web, with scripts on, the scene plays again at each cycle while at least half of it is in view and the page is visible; a cycle under way is never cut short. Nothing repeats by itself in CSS.
- **A scene may play once** and rest on its final picture. It ends within 4.5 s, so it has no Pause control. In the app the scene of an onboarding step and the path sky play once, when the screen appears: not again on a scroll, a keystroke or a return from the background. A data scene plays once, the first time its screen appears after the app opens, then stays still: these screens are visited often.
- **Motion starts where it can be seen.** A scene at the top of a page starts on load. A scene further down starts the first time at least half of it is in view. With scripts off, the scene at the top tells its story once and is still within 5 s; the others stay still. In the app a scene plays while it is on screen and the app is active.
- **The message arrives.** A delivery lights its route to the end: the block enters the recipient's phone, and the phone lights up in the message's colour in one step. On its way the block never covers a shape: it goes into a relay and comes out the other side. A message stopped on its way rests where it stopped.
- **Twinkle:** at most twelve stars in a scene, one at a time, changes at least 400 ms apart, spread over the composition and the whole cycle. Only single dots change: a plate, the whole mascot or the whole sky never changes brightness, so nothing can flash.
- **Pause.** Every scene that repeats has a Pause control: a real button named after its scene ("Pause: how a message travels", then "Play: how a message travels"; « Pause : … », « Lecture : … »). Pause shows the still at once and ends the repeat; Play starts the cycle from the beginning. It sits on `surface` beside the sky, or on a plate of `surface` in a corner of the sky, clear of its shapes, never on bare dots; at least 24 px on the web, 44 px on a touch screen, 44 pt in the app. It keeps the focus, and nothing is announced hop by hop. Where it cannot work (no script), it is not shown.
- **The still.** Under reduced motion, with scripts off once the first telling is over, when paused and in print, a scene shows its final state: the route lit up to where the message is, the message in place, a delivered recipient lit. Under reduced motion nothing moves and there is no Pause control. In the app, Low Power Mode does the same.
- **Interface motion** keeps each product's values. In the app: 180 ms for feedback to a touch, 250 ms for something entering the screen, 1.5 s for a highlight, one ease-out curve for all three; a press darkens or tints and nothing scales. On the site: hover is a colour or border change over 150 ms ease, nothing lifts. Every interface animation is off under reduced motion; a countdown becomes a fixed time, a hold-to-confirm sweep becomes a counter.
- A concept figure in the docs plays its mechanism once when it enters the viewport and shows its end state without a script or under reduced motion.

## Accessibility

Every product is held to WCAG 2.2 AA in both themes: text at 4.5:1, meaningful graphics and control outlines at 3:1. Targets are at least 44 pt in the app and 24 px on the web. The app follows Dynamic Type. The site is complete with scripts off.

- **Never by colour alone.** Shapes differ by form; a transport has its word; a status has its word; the dotted hairline has its word.
- **No text in a drawing.** Words are real text, so they follow the reader's size and language.
- **When room is short, things go in this order:** the plates give way to the key, then the mascot goes, then the sky. The sentence and the action stay. In the app, at accessibility text sizes, the scene of an onboarding step, a data scene, the path sky, the data map and the live drawing of the network are not drawn: the text says everything they show. Nothing scrolls sideways at 320 px, and nothing is clipped at 200 % text size.
- **Decoration is hidden** from assistive technology: the mascot, the pictograms, the stars. A scene is one image with a name (its title) and a description. Its plates repeat words the description already says, so they are hidden too; its key is a list with a name, hidden in the app, where the description says it all.
- **More contrast on request** (`prefers-contrast: more` on the web, Increase Contrast in the app): off dots and stars are not drawn, so only what carries meaning is left on the ground, and `border-control` takes the value of `fg-muted`.
- **Forced colours** (Windows high contrast): off dots and stars are not drawn; relays, phones and routes take the system text colour; the message takes the system highlight colour; meaning rests on form. The mascot and the dot pictograms keep their colours; a pixel icon takes the system's text colour, like its word.
- **Inverted colours in the app:** the mascot and the scenes are not inverted.
- **Fields and controls** whose outline is the only thing that shows where they are use `border-control`.
- **Motion:** a story told within 4.5 s, a slow repeat that a Pause control stops, nothing under reduced motion, a still that says the same thing.
- **Focus** is always visible: on the web every link, button and summary draws a solid 2 px `focus-ring` with a 2 px offset; in the app a field draws a 1.5 pt `focus-ring` border.

## Voice

Short declarative sentences. Concrete over clever. Say what it does, then what it does not do yet.

- Lead with the outcome in a few words, then the mechanism: "Messages that get through. Even when the internet doesn't."
- Short negatives position the product: "No phone number. No central server. Nothing to trust blindly."
- Name the real technology once it helps: "PQXDH (X25519 + ML-KEM) followed by a Double Ratchet." Never a vague superlative ("military-grade", "unbreakable").
- Be candid about status. Every page that describes Barking carries the prototype caveat: not audited, relays see client IPs, no public relay network yet.
- Stay calm on failure, and say only what is true: "No relay answers. Your messages wait here." A message that waits can expire, so never "nothing is lost", nor "everything has gone out" when none waits any more. The command-line tool still prints "network unreachable, nothing is lost": do not copy it.
- Address the reader as *you*. The product is *Barking*, never "we". Sentence case for headings and buttons ("See how it works", "Run a relay"). Product and binary names in code style: `barking`, `barking-node`, `barking-push`. The company is NakoCorp.
- **Eyebrows are code comments:** lowercase, starting with `// ` ("// why barking", "// how it works"), in `eyebrow`, in `accent`.
- **No em dash in interface text**, in English or in French. An aside is a colon, a comma, a new sentence or parentheses: "⚠︎ not sent, tap to retry".
- **Two languages.** The site and the app ship English and French. In French the site says « vous », the app « tu ». Write copy that survives translation: no idioms, no puns.
- **A French project,** said plainly, once per surface (the footer, the about screen, the app's welcome), beside the coq: "Projet français · Made in France", « Conçu en France ». Never as a security claim, never with a flag emoji.
- **Units:** KB with no decimals ("16 KB", « 16 Ko »). **Plurals** come from the string catalogue, in both languages.
- **Text fits:** every segmented control, button and inline title is checked in French at the largest accessibility size. Beyond three options or eight-character labels, use a menu. A screen whose content can outgrow it scrolls rather than truncates.

## Components

Grade 1 components are the same family in every product: flat, a 1 px border, Fira Code labels, the radius ladder, no shadow.

| Component | Rule |
|---|---|
| Primary button | `purple` fill (`accentFill` in the app), white Fira Code 600 label, `radius-btn`; hover or press `purple-d`. Disabled: `fill-disabled` fill, 1 px `border-disabled`, `fg-disabled` label, never an opacity on purple; it can say why in a line under it |
| Secondary button | 1 px outline, `fg` label; on the web a ghost button's outline turns `purple-l` on hover; in the app a press adds a `wash` tint |
| Danger button | 1 px `danger` outline and label; always in a danger zone at the bottom of the screen, 32 pt below the rest, on no card; opens a confirmation. A press thickens the outline, never a red tint under the label. The final button of a cancellation or a withdrawal in the console is solid: a legal control is never made less visible |
| Hold to confirm | the danger button's shape, held 2 s, a solid `danger` sweep; under reduced motion a "2… 1…" counter; assistive technology gets a named action |
| Field | a visible Fira Code label, `radius-field`, an outline in `border-control`; focus draws `focus-ring`; an error draws `danger` with a ✗ line; one hint read to assistive technology (the error, else the footer) |
| Card, form card | `surface-card`, `radius-card`, 1 px `border` and dividers; rows wrap their text |
| Tag | Fira Code 600 in the `tag` role, `radius-tag`; accent, neutral, ok or danger; tags wrap to the next line |
| Status | a glyph and a word: ● ok, ○ waiting (amber), ○ checking (`fg-soft`), ✗ down |
| Banner | info, warning or danger; `radius-chip`, 1 px edge; a warning is `warn-fg` on `warn-bg` edged with `warn-border`, its title and action in `warn-strong`; its kind said in words to assistive technology; an optional action on its own line |
| Table row | Fira Code headers, figures in tabular digits, a 1 px `border` between rows; cells wrap, never truncate |
| Section label | Fira Code 13/500, `fg-muted`, sentence case; the only in-page header |
| Empty state | what is missing, one sentence on what to do, one action. At grade 2 it is a moment tile with a small sky and the mascot |
| Link | `purple`, no underline, `purple-d` on hover; in the app a text link is Fira Code 13 in `accent`, with a 44 pt target |
| Navigation item | a 24 px pixel icon, then its word in Fira Code, both in the word's colour (`fg-muted`, `fg` when current); the current item is a `surface-alt` step with a 1 px `border-strong` and a heavier word, never a colour alone; at least 40 px high, 44 px under a coarse pointer (44 pt in the app) |
| Icon button | the secondary button's outline around a 24 px pixel icon, with an accessible name; at least 36 px square on the web, 44 px under a coarse pointer, 44 pt in the app. Beside a word, the icon comes first and is decoration |
| Device frame | the hairline frame around an app screenshot or the site's phone mock-up: a 1 px `border-strong` outline with `radius-panel` corners, drawn in CSS, at most 390 px wide, a phone's width; a screenshot keeps its own proportions inside it. No shadow, no gloss, and the image itself is never edited |

- **Selection** is `lilac` on Paper and `purple-d` on Ink.
- **Loading** is a spinner in the label colour, "In progress" for assistive technology, not tappable.
- **Sheets** have one dismiss, in the toolbar: Cancel when it discards a change, Close otherwise.
- **Calls to action** never sit in a list row: below the card, or in a bottom bar on `surface` with a 1 px top `border`.
- **Chat bubbles:** outgoing in `accentFill` with white text; incoming in `surface-card` with `fg` and a 1 px `border`; `radius-panel` corners with a `radius-tag` tail corner; the sans in the `body-large` role; italic only for a placeholder the app cannot read. Delivery is shown by an icon that changes shape (Pictograms and icons), never by colour alone. A reaction chip's state follows the same rule, and the emoji in it is content, never an icon.
- **Delivery timeline:** a log, like a traceroute; solid where the message went, dashed ahead; times in tabular Fira Code; nothing drawn after a stop.
- **Avatar:** the picture the person gave the contact, else the initial on one of six fill and text pairs, stable per contact.
- **Fingerprints:** groups of 4, a space between groups, `·` every 2 groups; read group by group to assistive technology.
- **Haptics in the app:** success when something is created, verified or matched; error when a check fails; a light impact on send; a warning when a hold completes.
