# A0 0.2.0 | Language contract

A standalone program is a single UTF-8 file of up to 1 MiB. Outside a quoted string, a comment starts with `#` and runs to the end of the line. Blank lines are ignored. Whitespace separates tokens. Each instruction occupies one line.

```text
fn clamp x:i64 high:i64 -> i64
  low = max x 0
  value = min low high
  ret value
end
```

After `fn`, write the function name, zero or more `name:type` parameters, an arrow, and the return type. The body contains zero or more assignments of the form `name = instruction arguments`, one `ret value`, and `end`. Names must match `[a-z][a-z0-9_]{0,63}`. The names `true` and `false` are reserved. Parameters and local bindings cannot shadow existing local names. A value is a signed decimal integer in the i64 range, a bool, a text literal, a variant, or a previously defined name. Expressions cannot be nested.

## Host capabilities

`data = read_file path` borrows a text path and declares an owned text result. It costs one instruction. This version supports checking the request only. No file adapter or grants are installed. Paths and other strings never grant authority.

The `io` array from `inspect` lists distinct required capabilities in stable order. Pure functions have `[]`. A reader requires `["file.read"]`. Callers inherit every requirement, including both branch arms, all match arms and callbacks even for empty buffers.

Before running or building an entry, the host checks its requirements against its own grants. Missing grants give E_CAPABILITY before any instruction executes. Batch and trace follow the same rule. Test suites check every test entry before running any test. Emitted Rust exports for denied functions return E_CAPABILITY immediately. Unrelated pure functions remain usable. Desktop checking requires a pure view and verifies grants for init, update and any required plan_edit.

## Projects

Use `a0c check --root DIR main.a0` for a project. The same option goes before the entry file for `test`, `inspect`, `run`, `emit` `build` and project `patch`. Standalone commands need no manifest. The in-memory `compile` and `patch` operations remain single-file.

Write one named import per line before any declarations. Given `math.a0` containing the clamp example above, this entry returns 7 with `a0c run --root DIR main.a0 main`.

```text
import math.a0 clamp as bound
fn main -> i64
  result = call bound 10 7
  ret result
end
```

Omit `as bound` to use the declared name. Only functions declared in the named file can be imported. A missing function gives E_IMPORT. Other functions stay outside the caller's scope. Local functions and import aliases must be distinct (E_DUP_FN). Record and enum names must be unique across the project and stay local to their declaring file. Imported signatures use built-in types only (E_IMPORT_TYPE). Only the entry can declare a desktop.

Entry and import paths are relative to DIR, separated by forward slashes. Import paths are unquoted tokens. Empty components, absolute paths, backslashes, colons, `.`, `..` and canonical paths outside DIR give E_PATH. Files must be regular UTF-8 files. The loader visits dependencies in import order before their caller, counting each canonical path once. The entry counts toward the limits of 64 files and 1 MiB total (E_LIMIT). Import cycles give E_MODULE_CYCLE. Function cycles give E_CYCLE.

Project source diagnostics and spans identify the root-relative module. Offsets and lines refer to the original file including imports. Project `check` lists qualified names. Use `inspect --root DIR main.a0 math.a0::clamp` to see the module, declaration span and qualified callers and callees. Entry functions also accept bare names for inspection. Run entry functions by bare name.

Use `inspect [--root DIR] FILE FN --slice callers|callees --depth D --bytes B` for a dependency slice. D and B are nonnegative integers. Starting at distance zero, visit each reachable function once through distance D in breadth-first order. For each function, callers follow compiler declaration order and callees follow sorted resolved symbol order. Include callbacks and alternative branches. Each node carries its function name (qualified in projects), distance, params, output and moves. Moves are [local or local.field, source line] pairs for ownership transfers, including returns, in line order. No bodies are included.

The response contains `revision`, `nodes` and `omitted`. Keep the longest complete prefix fitting B UTF-8 bytes including the final LF. Count omitted functions within D only. If even the empty envelope exceeds B, return E_LIMIT with minimum_bytes. The revision is lowercase SHA-256 of exact standalone file bytes. For projects hash byte FF followed by ASCII A0-project and all loaded modules in dependency-first loader order, entry last. For each module hash its root-relative path and original source, each prefixed by its UTF-8 byte length as a little-endian u64.

### Local libraries

Start a project file with `library ratio@v1 safe_ratio` before imports. Package and version are A0 identifiers. List one or more distinct local functions after the identity. Only these exports can be imported. Missing or private functions give E_IMPORT and exported signatures must use built-in types (E_IMPORT_TYPE). Ordinary modules keep their import rules.

Consumers write `import ratio.a0 ratio@v1 safe_ratio` with an optional `as ALIAS`. Paths remain project-root relative. Each package has one canonical file across the graph. Duplicate providers, invalid library headers, missing or mismatched library pins and pins on ordinary modules give E_LIBRARY. A missing file gives E_IO. Existing cycle and size checks apply.

Treat each identity as immutable. Change the version for source changes and update pins after checking compatibility. Pins compare exact labels only. Commit sources together to preserve the bytes. A separate manifest could inventory dependencies but would duplicate information in imports. Source headers suffice for local reuse without downloads or install hooks.

Run both consumers and the first consumer's test from the repository root with a local compiler and Rust toolchain.

```sh
a0c run --root examples/local first.a0 main
a0c run --root examples/local second.a0 main
a0c test --root examples/local first.a0
```

The first divides 84 by 2 and returns 42. The second divides 12 by zero and returns the library fallback of 0.

## Instructions

| Instruction | Inputs | Result and behavior |
|---|---|---|
| `parse_decimal input places` | borrowed text, i64 | Exact scaled i64. Invalid input or overflow gives E_ARITH. |
| `format_decimal value places` | two i64 values | Owned text with exactly places fractional digits. Allocation failure gives E_ALLOC. |
| `scale value numerator denominator` | three i64 values | Multiply then divide, rounding once to nearest i64 with ties away from zero. Zero denominator or rounded overflow gives E_ARITH. |
| `add sub mul div rem` | two i64 values | i64. Overflow or a zero divisor terminates execution with E_ARITH. Division rounds toward zero. A nonzero remainder has the sign of the dividend. Both div and rem return an error for MIN and −1. |
| `min max` | two i64 values | The smaller or larger value, respectively. |
| `lt eq` | two i64 values, or for eq two texts or two values of the same enum | bool. lt tests x < y and eq tests x == y. |
| `select c a b` | bool, i64, i64 | i64. Selects a or b. Both values have already been computed. |
| `buf` | none | An empty buffer of i64 values. |
| `len b` | buf | Length as i64. Preserves b. |
| `get b i` | buf, i64 | i64. Preserves b. Indices start at zero. An out-of-bounds index produces E_BOUNDS. |
| `some x` | i64 | Creates a present `option<i64>`. |
| `none` | none | Creates an absent `option<i64>`. |
| `is_some x` | `option<i64>` | Handles the option and returns true for a present value, false for absence. |
| `lookup b i` | buf, i64 | `option<i64>`. Borrows b and returns the element or absence for any invalid index. |
| `try_get b i` | buf, i64 | `result<i64>`. Borrows b and returns the element or a recoverable E_BOUNDS for any invalid index. |
| `unwrap_or x fallback` | `option<i64>`, i64 | i64. Returns the element when present and fallback otherwise. |
| `recover x fallback` | `result<i64>`, i64 | i64. Returns the successful value or fallback on E_BOUNDS. |
| `set b i x` | buf, i64, i64 | Consumes b and returns the same buffer after replacing the element at index i with x. The length stays the same. Indices start at zero. An out-of-bounds index produces E_BOUNDS. |
| `push b x` | buf, i64 | Consumes b and returns the buffer with x appended. Failure to reserve capacity produces E_ALLOC. |
| `find data predicate` | buf, function (i64) -> bool | Borrows data in increasing index order. Returns the first item satisfying predicate as a present option<i64> and stops immediately. Empty input or no match returns an absent option. An incompatible predicate gives E_TYPE. |
| `filter data x` | buf, i64 | Borrows data and returns a fresh buf containing all items equal to x in input order. |
| `text_buf` | none | An empty `buf<text>`. |
| `text_append data x` | `buf<text>`, text | Borrows both inputs and returns a fresh buffer with x appended. |
| `text_filter data x` | `buf<text>`, text | Borrows both inputs and returns a fresh buffer containing all items exactly equal to x in input order. |
| `text_get data i` | `buf<text>`, i64 | Borrows data and returns an owned copy of the indexed text. Indices start at zero. An invalid index produces E_BOUNDS. |
| `text_len data` | `buf<text>` | Borrows data and returns the item count as i64. |
| `fold data seed step` | buf, i64, function (i64, i64) -> i64 | Borrows data. Starting at seed, replace the accumulator with step(accumulator, item) in increasing index order. Empty input returns seed. An incompatible step gives E_TYPE. |
| `call f args…` | as specified by f's signature | The result of f. |
| `match e a:f b:g args…` | enum and shared arguments | Calls only the function named for the active variant. |
| `branch c f g args…` | bool and arguments shared by f and g | Calls only f for true or only g for false. Both functions must have identical parameter and return types. |

### Decimal conversion

Each decimal instruction costs one step. A scaled i64 counts units of 10^(-places). Both text operations require 0 through 18 places (E_ARITH otherwise). Fixed point preserves every i64 endpoint and exact decimal ties. Binary floating point can lose low digits near those endpoints and approximate decimal fractions.

Parse the entire ASCII pattern `[+-]?[0-9]+([.][0-9]+)?`. Leading zeros are allowed. Reject whitespace, exponents and more than the requested number of fractional digits, even extra zeros. Pad shorter fractions on the right. The scaled integer must fit i64. Formatting uses a minus only for negative values, at least one integer digit, no redundant leading zeros and a point only for positive precision. For example, `"-0.5"` at two places parses to -50 and formats as `"-0.50"`. At zero places both -9223372036854775808 and 9223372036854775807 round-trip.

Scaling uses an exact i128 product. For example, `scale 5 1 2` gives 3 and `scale -5 1 2` gives -3. Negative divisors are allowed. Parsing and formatting never round.

### Options and results

The two built-in scalar types `option<i64>` and `result<i64>` carry an i64 on success. A declared enum has no payload. Propagate either scalar explicitly through matching parameters, record fields or `ret`. Each parameter or local of these types must be handled or passed on at least once (E_UNHANDLED at its definition). Stored fields follow normal record rules. Both handlers cover all alternatives and require an already evaluated i64 fallback. A mismatched type gives E_TYPE. Each new instruction costs one step. Only `try_get` turns a bounds failure into a recoverable error. Bounds failures from `get` and `set`, E_ARITH, E_ALLOC and E_LIMIT remain fatal.

CLI JSON uses an integer for every success, including -1, `null` for absence and the string `"E_BOUNDS"` for a recoverable error. The same encoding applies to record fields. Invalid arguments give E_ARG.

```text
fn demo b:buf -> i64
  x = lookup b 0
  y = unwrap_or x 42
  ret y
end
```

Fixed-arity instructions report E_ARITY before checking operand types. Function names count as arguments, so `fold` takes three arguments.

Scalars are copied. A buffer has one owner. Passing a buffer to a `buf` or `buf<text>` parameter or returning it transfers ownership. `branch` passes the buffer once. Reuse produces E_MOVED with the line number of the move. An unused buffer is freed when it goes out of scope. Use `&buf` or `&buf<text>` for read-only parameters. Calls and branches use ordinary arguments. The signature borrows the buffer for that call only, without copying it. Multiple parameters may borrow the same buffer. Combining a borrow and a move of that buffer in either order gives E_MOVED. The span points to the borrow and related points to the move. A borrowed integer buffer supports `len`, `get`, `lookup`, `try_get`, `find`, `filter` and `fold`. A borrowed text buffer supports `text_len`, `text_get`, `text_append` and `text_filter`. A borrow may be forwarded to a parameter of the same type. Consuming it, including returning it or storing it in a record, gives E_TYPE. Declaring a borrowed buffer as a field or result gives E_TYPE_NAME. CLI inputs use the JSON array of the corresponding owned type.

The core language provides no explicit pointers or access to files, the network, time, or randomness.

Functions may appear in any order. Direct and indirect cycles produce E_CYCLE, including cycles through an unselected branch. Fold and find callbacks count as call edges. Recursion is forbidden. Call depth starts at 1 and is limited to 64. Each assignment and `ret` counts as one step, plus the cost of any calls. For `branch` and `match`, add the cost of the more expensive branch. The limit is 1,000,000 steps per function entry. These limits do not bound compiler time or process memory.

Each external entry starts with 1,000,000 steps. Charge one step before each assignment and return, plus one before each visited input item in `fold`, `find`, `filter`, `text_append` and `text_filter`. Nested calls, selected branches and callbacks debit that same counter. Stop on the first error. An unpaid step raises E_LIMIT at runtime. The static check still limits the cost excluding iterations. For functions containing or transitively reaching any of these operations, `inspect` returns JSON null for `max_steps`. Other functions retain their numeric bound.

## UTF-8 text

A `text` value owns up to 1,048,576 UTF-8 bytes. Source literals and CLI arguments use double-quoted JSON strings on one line. JSON escapes include `\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t` and `\uXXXX` (use a surrogate pair for supplementary characters). Invalid or unterminated literals give E_TEXT. Spaces, #, = and colons inside strings are data. CLI results use JSON strings too. For compatibility a record or enum named `text` takes precedence in function signatures. Record field types always refer to built-ins.

`eq a b` compares text exactly without normalization. `concat a b` returns fresh text. It checks the byte sum before allocating the result, giving E_LIMIT for overflow or excess length and E_ALLOC for a failed reservation. `bytes s` and `scalars s` return i64 counts of UTF-8 bytes and Unicode scalar values respectively. All four operations borrow their inputs. Calls, returns and record construction move text. Reuse after a move gives E_MOVED.

```text
fn label -> text
  result = concat "a # b" "!"
  ret result
end
```

## Collections

`buf` stores i64 values and uses `push` for ownership-transferring append and `lookup` for optional lookup. A stored zero is a present option. Filtering preserves duplicates and returns an empty buffer for empty input or when nothing matches. The integer filter bounds its work and number of appended items with the shared step budget.

`buf<text>` is a concrete owned buffer of UTF-8 strings. Its limit is 4,096 items and 1,048,576 combined UTF-8 bytes. CLI arguments and results are JSON arrays of strings, including inside record fields. An input over either limit gives E_ARG. An operation that would build a result over either limit gives E_LIMIT. Reservation failures give E_ALLOC. The append operation copies existing items and the new item. Filtering uses exact text equality and copies each match. These operations leave their source buffer intact on success and on error. Use `text_len` and `text_get` for indexed reads. An empty string at a valid index is ordinary text.

## Records

Declare named record types before functions, one declaration per line. Each record has at least one field. Field types are `i64`, `bool`, `option<i64>`, `result<i64>`, `text`, `buf` or `buf<text>`. Record and field names follow the identifier rules. Record names must be distinct from built-in types (except `text`) and other record names. Different record names denote distinct types.

```text
record state data:buf selected:i64
fn init items:buf -> state
  s = make state data:items selected:1
  ret s
end
fn current s:state -> i64
  i = read s selected
  items = take s data
  value = get items i
  ret value
end
```

`make` initializes each field exactly once in any order and moves buffer and text arguments. `read` copies a scalar. `take` moves one buffer or text field. Other fields remain available. Passing or returning a record moves the entire record. Moving it after a field transfer, taking a field twice or accessing a moved record gives E_MOVED with the original move line. Each instruction costs one step.

Duplicate type names give E_DUP. Missing, duplicate, malformed or unknown fields give E_FIELD. A wrong value type, reading a buffer or text field or taking a scalar gives E_TYPE. Unknown or nested field types give E_TYPE_NAME.

`inspect` uses the declared record name in parameters, binding types and output. Record inputs and results use JSON objects with each declared field exactly once. Pass each object as one CLI argument. Missing, duplicate, unknown or mistyped fields give E_ARG.

### Typed JSON codec

The Rust library methods `Program::decode_json(type_name, input)` and `Program::encode_json(type_name, value)` use the checked program's types. They support scalar types, integer and text buffers, and declared records with their supported fields. Enum values use their declared signed integer codes. An absent option encodes as JSON null, and a present zero encodes as 0. A recoverable bounds result encodes as the JSON string `"E_BOUNDS"`. Integers stay signed 64-bit JSON numbers.

The codec limits input and output to 8,388,608 bytes, input to 16 nested objects or arrays, and integer buffers to 1,000,000 items. Existing text and text-buffer size limits also apply. The decoder rejects duplicate decoded object names, including pairs that differ only by JSON escaping. Malformed JSON and duplicate members give E_JSON. Missing, unknown or mistyped fields and invalid enum codes give E_TYPE. Exceeding a codec limit gives E_LIMIT. Unknown type names give E_TYPE_NAME. CLI structured arguments use the same type checks and duplicate rejection and retain their E_ARG interface.

## Closed enums

Declare a nonempty enum before functions, for example `enum action select:0 edit:1 undo:2`. Each variant needs a unique name and an explicit, unique signed i64 code. Duplicate names or codes give E_DUP. Types share a namespace with records. Enums are copied and may be function parameters, results and local values. Record fields retain their existing types.

Use `action.edit` or infer `edit` from a parameter, return type or the other operand of `eq`. Locals take precedence over bare variants. Unknown variants give E_UNKNOWN. A different enum or a raw integer in an enum position gives E_TYPE. `inspect` lists resolved literal uses in `variants` with enum, variant and code.

In `match action select:choose edit:change undo:restore data payload`, the first operand is an enum local or a qualified variant. Give each variant exactly once in any order using bare labels. Missing or duplicate arms give E_BRANCH and unknown labels give E_UNKNOWN. All functions must have identical parameter and result types (E_BRANCH). Every target participates in cycle, depth and cost checks. Only the selected call spends runtime steps. Shared arguments move or borrow once as for `call`. A moved owner remains unavailable after the match. An owned result binds a new owner on every path.

Generated host entry points convert integer arguments by matching declared codes and reject unmapped codes with E_ACTION. A0 calls pass typed variants directly. The CLI accepts declared codes, bare names or qualified names, rejects invalid arguments with E_ARG and prints enum results as codes.

## Desktop applications

Put one of these declarations before enums, records and functions. The action names in order define IDs 0, 1 and 2. A wrong action list gives E_ACTION. Unknown views, duplicate or misplaced declarations, missing entries, incompatible signatures and wrong field sets give E_DESKTOP. The compiler checks this interface before Rust emission.

- `desktop meter reset remove add` uses i64 state. `init() -> i64`, `update(i64, i64, i64) -> i64` and `view(i64) -> display` supply the initial count, next count and meter projection. The display record contains exactly `used:i64 left:i64 unit:i64` in MiB. Reset, Left and Right use payload 0. Counts must fit the displayed capacity.
- `desktop list select edit undo` uses `record state data:buf selected:i64 sum:i64 undo_index:i64 undo_value:i64`. Define `init() -> state`, `update(state, i64, i64) -> state` and `view(i64, i64, i64) -> display`. The view receives selected, sum and undo_index and returns `record display selected:i64 sum:i64 can_undo:bool`. Use -1 for no undo. Selection carries a zero-based index, edit carries a signed i64, and undo carries 0.

The desktop signatures show legacy i64 action slots. The second parameter of `update` may instead use an enum with exactly the desktop names and corresponding codes, in any declaration order. The fifth parameter of `plan_edit` must use the same type. A mismatched mapping gives E_ACTION.

The host calls init once and dispatches each event as update(current, action, payload). It commits only after update and view succeed. For legacy owned lists it stages a temporary O(n) copy per event, discarded on failure and never stored as undo history, so failures preserve the previous buffer. The view receives only copied scalars. Rust renders list values by borrowing the committed buffer. The host supplies no OS handles or commands.

The number editor uses `desktop list select edit undo checked_sum_edit`. The compiler checks `plan_edit(&buf, i64, I, i64, A, i64) -> delta` taking data, selection, undo index, undo value, action and payload. A is the same action type as in update. I is `option<i64>` in the editor and `i64` in legacy programs. The same I applies to state.undo_index, the last view parameter and both index and undo_index in delta. The other delta fields selected, value and undo_value are i64. Absence is JSON null (legacy -1). An absent write index preserves data and sum. An absent undo index disables undo and the stored value is ignored. Selection leaves the undo target unchanged. Undo restores the latest edit once and preserves selection.

The host calls the shared planner in place of the owned update. It checks the write index (E_BOUNDS), then the length limit of 1,000,000 items (E_LIMIT). The reference sum starts at zero and adds each i64 in order with the replacement substituted. Any overflowing prefix gives E_ARITH even if later terms cancel it. The first successful write caches the sum and the sum of absolute values in u128. If the updated magnitude is at most i64::MAX, every prefix and the sum excluding the replaced item fit, so checked subtraction and addition suffice in constant time. Otherwise the host repeats the ordered scan. Host work is separate from A0 steps. The owned update always uses the reference fold on writes and retains its normal budget.

Before committing, the editor host checks selection and any present undo index and requires the view to match selection, sum and undo availability (E_RANGE). Only then does it write at most one element and replace the cache, metadata and display. Errors preserve all committed state without copying the buffer.

Build with `cargo build --locked --release -p a0-desktop`. The environment variable `A0_APP` selects a file stem under `examples/`, defaulting to `memory`. Changing the selector or selected source triggers regeneration.

### Declarative view manifests

`a0c view-check FILE VIEW.json` checks the schema 1 layout against a compiled A0 program. It returns the control count and the combined visible list row limit. The desktop build reads the selected example's sidecar from `examples/views/` and validates it before emitting the renderer bindings. The original desktop declarations still validate legacy entry signatures and select the checked replacement transaction where declared.

The top-level fields are `schema`, `init`, `view`, `inputs` and `rows`. Name a pure no-argument initializer and a pure view function returning a record. The initializer's result is the state type. `inputs` names state fields in view parameter order. Use `state` to project the whole state when it is a scalar or integer buffer. The projection copies scalar values and can pass integer buffers to `&buf` parameters. This keeps ownership with the host for the entire view evaluation. Capability requirements inherited through calls are rejected before emission.

Each row contains one to four controls. There are at most 16 rows and 16,384 UTF-8 bytes in a manifest. Each control has a unique A0 identifier as `id`, a `kind`, and a `label` of one to 96 UTF-8 bytes without control characters. Duplicate object members, unknown fields, invalid bindings and out-of-range limits produce E_VIEW.

| Kind | Additional fields |
|---|---|
| `label` | Optional `value` names an i64, bool or text field in the display record. |
| `meter` | `used` and `left` name i64 display fields with the same units. |
| `button` | `on` names the event binding. Optional `enabled` names a bool display field. Optional `shortcut` is one of `left`, `right` or `r`, unique across the view. |
| `input` | `on` names the submit event binding. `payload` is `i64` or `text`. |
| `list` | `items` names an integer buffer in the state and `selected` an i64 in the display record. `rows` is a visible row limit from 1 to 128. `on` receives the original zero-based index as i64. |

A binding names a pure function taking state and the control's payload, and returning the same state type. A plain button binding takes state alone. An enum binding `function.variant` passes the enum value as the second argument and the payload as the third. Enum-bound buttons supply i64 zero. For example, `update.edit` uses the declared `edit` variant of `update`'s enum parameter.

The renderer is responsible for a combined limit of 256 visible list rows, clipped display text, and staging pending text input up to 256 UTF-8 bytes per input. The manifest selects controls from a closed set and supplies field, function and enum names. It grants no host handles or execution authority. Process input by validated control ID in input order. For list rows use the pair of control ID and original row index. Render from committed state. Commit an event only after the update and the view succeed. If an event fails, keep the prior display and state and expose the diagnostic through the host.

### Editor snapshots

`a0c editor-data --root DIR FILE save HANDLE` takes a UTF-8 JSON integer buffer on stdin. `a0c editor-data --root DIR FILE load HANDLE` returns the validated list and checked sum. `FILE` is the A0 source and the host explicitly grants `DIR` as a separate storage root. A handle is one A0 identifier, excluding reserved Windows device names, and maps to `HANDLE.json`. Saved handles are immutable. Reusing an occupied handle gives E_STALE. Load rejects symbolic links, reparse points and nonregular files. The grant assumes a stable host-controlled directory and ancestors.

Save applies the codec limits and checks the ordered sum before staging bytes. Publication requires same-filesystem hard links. A cancellation observed before publication removes the staged file and gives E_CANCELLED. Success creates the final name atomically. This storage adapter supplies validated host data and grants no filesystem authority to a running A0 function.

## Compatibility baseline

Treat 0.2.0 source syntax and the a0c protocol below as independent contracts. Files have no version directive. `--version` identifies the compiler build. Preserve existing valid programs and client requests across revisions. Each intentional break requires approval, a before/after migration example for the affected contract and a negative test for each changed rule.

| Surface | Required behavior | Regression probe |
|---|---|---|
| Parsing | Preserve line boundaries, comments and forward calls. | Missing `end` after a valid return gives E_END. |
| Types | Preserve signatures and operand types. | `add true 1` gives E_TYPE and `add 1` gives E_ARITY. |
| Ownership | Keep borrow and transfer points. | Returning the input of `push` gives E_MOVED with `moved_at` and the reuse line. |
| Evaluation | Preserve checked arithmetic and lazy branches. | `run examples/ratio.a0 main` returns 42 and `run examples/state.a0 main` returns 34. Executed division by zero gives E_ARITH. |
| Cost | Preserve static bounds and shared runtime charging. | `inspect examples/editor.a0 assemble` has null `max_steps`. An attempted step 1,000,001 gives E_LIMIT. |
| Diagnostics | Preserve exit status, channel, code and location fields. | A duplicate function name gives E_DUP_FN before a body type error. Runtime errors from `run` include `"stage":"runtime"`. |
| JSON | Preserve field names, value types, array order and tuple widths. Object key order and diagnostic prose may vary. | `inspect` exposes `params` as [name, type] pairs and `bindings` as [name, type, RHS] triples. |
| Patches | Match function and binding by name and compare the normalized RHS. | Applying `examples/change.json` twice to successive versions of `examples/ratio.a0` gives E_STALE on the second attempt. |

Compilation stops at the first failing phase. Parse the file, check the desktop interface, collect function signatures, check bodies in source order, then check graph costs and cycles. For `run`, compilation precedes argument validation.

## a0c protocol

You can prefix the commands below with `cargo run -q --locked --release --`. The CLI writes errors to stderr as a single JSON object with a `code` field. Exit status 1 indicates an error and 0 indicates success. Source lines start at 1. A line of 0 means no source location is available.

CLI diagnostics include `span`, null when there is no precise token. Each span gives zero-based UTF-8 byte offsets `start` (inclusive) and `end` (exclusive) in the original source, plus one-based `line` and `column` at the start. Columns count Unicode scalar values, including one for each tab. Patch validation uses the proposed source. For E_MOVED, `span` identifies the rejected use and `related` identifies the first move. The original `moved_at` line remains available. Duplicate functions link to the original declaration and mismatched branches link to the first target. Type errors expose `expected` and `actual` as type names, a list of alternatives or signatures with `inputs` and `output`. Arity errors use counts.

| Command | Output on stdout |
|---|---|
| `contract [OP]` | Stable JSON with schema and compiler versions, features, types and an ordered operations array. Supplying an operation name selects one entry. Unknown names give E_OP. |
| `test FILE` | Runs standalone or project entry tests in declaration order. Prints JSON with total, passed, failed and failures, including zero counts for an empty suite. |
| `check FILE` | JSON listing functions in source order. |
| `fmt FILE` | Prints checked standalone source with a final newline, two spaces inside functions and one space between tokens or before inline comments. Blank lines become empty lines. Token spellings and comments from # onward are preserved. Lines end in LF except when a comment ends in a literal CR. That line uses CRLF so the comment retains its CR. |
| `fmt --check FILE` | Prints `{"formatted":true}` for identical bytes. Otherwise reports E_FORMAT for valid source needing formatting. Both modes report compiler errors for invalid input and E_LIMIT if output exceeds 1 MiB. Neither writes files. |
| `inspect FILE FN` | JSON with parameters, types, instructions, direct callers and callees, max_steps, max_depth, and io. |
| `emit FILE` | Rust function definitions without a system entry point. |
| `run FILE FN [ARGS…]` | JSON with a value field after temporary compilation. Arguments may be i64, true, false, a JSON string, a JSON array of i64 values or strings, a record object, or an encoded option or result. Pass each JSON value as one argument. |
| `batch FILE FN ROW [ROW...]` | Each row is a JSON array of i64 arguments for one entry accepting only i64 parameters. For example, `a0c batch examples/ratio.a0 safe_ratio "[84,2]" "[84,0]"` returns ordered `calls` with values 42 and 0. |
| `trace FILE FN [ARGS...]` | Like `run`, with bounded instruction events on success or runtime failure. |
| `build FILE -o OUT` | JSON with a path field. Builds an optimized executable for the current system. Requires a main function with no parameters. |
| `patch FILE EDIT.json [-o OUT]` | Without -o, prints the proposed source with a trailing newline. With -o, writes the candidate file and returns JSON with a path field. |

The optional batch command compiles once per invocation. Its temporary executable belongs to that checked program and function signature with a single compiler version, target and set of flags. Every new invocation compiles again. Each row runs in a fresh process with the usual budget. Each call reports `reused` and `elapsed_us` including argument parsing, execution and output decoding. The first includes entry generation and native compilation. Source checking and final JSON serialization are excluded. The first failure aborts the batch. Combined child stdout is limited to 8 MiB.

A test is a function with a name beginning with `test_`, no parameters and a bool result. Other signatures are ordinary functions. Returning true passes. Returning false gives E_ASSERT. For example, run `a0c test examples/editor.a0`. This convention uses the existing type and ownership checks without adding an assertion instruction or granting any I/O. The runner compiles once and starts a fresh process in a separate temporary directory per case with the usual A0 step budget and a ten-second execution limit. A runtime error or timeout (E_LIMIT) fails just that case. After any failures the summary goes to stderr with code E_TEST and exit status 1. Each failure gives its code, path, function and one-based declaration line. Compilation errors, host setup errors and cancellation abort the suite.

In contract schema 1, inputs follow source order. A null arity means the final input expands according to the record fields or function signature. For `by_type`, copy scalars, borrow `&buf` and `&buf<text>` parameters and transfer ownership of `text`, `buf`, `buf<text>` and records. Branch targets must share a signature. Costs count assignment steps plus the indicated nested work. Each return costs one additional step. Diagnostics list operation-specific errors. General lookup, type, arity, move and budget errors and errors propagated from callees also apply.

An executable produced by `build` prints only its result. On a runtime error, it writes only the error code to stderr and exits with status 2. `run` wraps that error in a JSON diagnostic with the runtime stage marker.

For checked instruction failures, `run` and `trace` include the failing `site` and `frames` from that site outward to the entry point (at most 64 frames). Each site has a function name (path-qualified in projects), binding name and one-based source line. A return step uses `ret`. Host failures have no instruction site.

`trace` adds a `trace` object with the first 64 attempted assignments and returns in execution order as `events` using the same site format. Its `truncated` flag is true if more events occurred. Skipped branches produce no events. Events expose no operand or intermediate values and consume no A0 steps. Replay the same input for a new trace. There are no interactive steps or breakpoints.

During native compilation or supervised execution, an interrupt gives E_CANCELLED. Exceeding the wall-clock or captured output limit gives E_LIMIT. These host diagnostics have no runtime stage marker. See the [local CLI trust model](TECHNOLOGIES.md#local-cli-trust-model) for the limits and platform behavior.

### Safely changing one instruction

```json
{"function":"main","binding":"result","expect":"call safe_ratio 84 2","replace":"call safe_ratio 84 0"}
```

Use exactly four string fields. Take `expect` from the third field of the corresponding `bindings` entry in `inspect`. Use a single space between tokens. The `replace` field accepts one right-hand side and cannot contain a newline or an unquoted # or =. The patch preserves comments and indentation. The compiler rechecks the entire program. E_STALE indicates that the current instruction differs from `expect`, E_TARGET means the target is missing, and E_AMBIGUOUS means multiple entries match. The `expect` condition covers one instruction. Review the diff before accepting concurrent changes elsewhere.

For an atomic batch use `a0c patch --root DIR main.a0 EDIT.json -o NEW_DIR`. Supply the project revision from inspect --slice and a nonempty array. Each edit has exactly five string fields. Use the canonical root-relative module path, local function name and binding name. The reserved binding @signature replaces a whole same-name declaration. Use one space between expected tokens.

```json
{"revision":"<project SHA-256>","edits":[
  {"module":"lib.a0","function":"id","binding":"@signature","expect":"fn id x:i64 -> i64","replace":"fn id x:i64 y:i64 -> i64"},
  {"module":"main.a0","function":"main","binding":"a","expect":"call id 1","replace":"call id 1 2"},
  {"module":"main.a0","function":"main","binding":"b","expect":"call id a","replace":"call id a 3"}
]}
```

All targets refer to the same checked input bytes. Duplicate targets fail with E_EDIT, missing targets with E_TARGET and stale revisions or expectations with E_STALE. Each edit occupies a distinct line. After checking the complete candidate, publish only reachable source files by one directory rename without overwriting an existing path. Use ordinary files and directories so canonical paths reproduce imports. Use a fresh sibling directory for output. Windows, Linux, Android and Apple systems support publication where the filesystem permits it. Other systems return E_IO. Success returns ok and path. Source files are never written.

Use `a0c patch --root DIR main.a0 EDIT.json --preview [--bytes B]` to validate the batch in temporary storage without publishing it. The JSON includes input and candidate revisions. Changes list directly edited functions and transitive callers in either checked graph, with qualified names, parameters, output, moves, direct calls, maximum depth and step bounds before and after. Dynamic bounds are null. Token-equivalent edits have no impact. A parameter rename can affect its callers but leaves unrelated modules out.

The tests array names affected candidate test predicates. Preview recommends checks and does not execute them. A focused selection assumes pure A0 functions and static calls. Run the full required suite when suite is full. Effects are marked unknown for any host requirements in either program, dynamic costs, changed test inventories, missing test coverage of any edited function or incomplete output. The default budget is 65536 UTF-8 bytes including the newline. If details exceed it, omitted counts all affected functions and both arrays are empty. E_LIMIT reports the minimum for that fallback. Preview never replaces required handoff checks.


For E_TYPE, E_ARITY, E_BRANCH, or E_MOVED, check the signatures and the original ownership transfer. E_CALLEE indicates a missing callee. For E_LIMIT, reduce the input size or cost. E_EXISTS protects an existing output file. For E_BACKEND, check the rustc message and whether the linker is available.

## Editor queries

Pipe the complete unsaved UTF-8 buffer to `a0c editor [--root DIR FILE] REV LINE UTF16`. With a root, FILE selects an existing entry and imports come from disk. No files are written. REV is an unsigned 64-bit request number. Use zero-based lines and UTF-16 code units for the cursor and returned definition. For example, on `ret renamed` on the third line, use `editor 2 2 4`.

The JSON response echoes revision. A compiler failure returns diagnostic with normal compiler positions and an additional zero-based utf16 column on spans when the source is available. Success returns a null diagnostic. On checked code, symbol gives the definition and hover for a function, parameter or binding at the cursor. An empty module denotes a standalone buffer. Local ownership describes the declaration. Moves list transfers including fields and returns with one-based lines as in inspect. Outside supported names or on errors symbol is null.

Keep one `a0c::editor::Document` per open buffer. Call begin before dispatching each query, including after edits to dependencies. Pass the returned revision to the CLI or `editor::query`. On the editor thread, publish only responses returned by accept. Call cancel with the request number to discard a pending result. Other clients must likewise discard replies unless the revision matches their latest pending request. Never reuse numbers while older replies can arrive.

For repeated in-process project checks, keep a `ProjectCache` on the check worker and use `check` or `query`. The latter accepts the same unsaved entry text, revision and cursor as the uncached editor query. Body reuse applies to valid modules with matching source and resolved import signatures. Costs and required capabilities are computed over the current graph. Cache statistics describe the last successful snapshot.

The one-shot CLI needs no persistent service. A thin LSP adapter could reuse the in-process API to avoid process startup at the cost of managing document lifetimes and idle resources.
