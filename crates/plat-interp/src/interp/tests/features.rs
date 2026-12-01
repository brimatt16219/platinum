//! Records, variants, `match`, `?`, closures, blocks, and methods.

use super::*;

/// What all the programs here declare.
const PRELUDE: &str = "
type Point = { x: Int, y: Int }
type Line = { from: Point, to: Point }
type Bag = { items: List[Int], run: fn(Int) -> Int, full?: Bool }
type P = Point
type Small = Point where self.x < 10
type Shape =
  | Circle(radius: Int)
  | Rect(w: Int, h: Int)
  | Dot
opaque type UserId = Int

trait Describe {
  fn describe(self) -> String
  fn twice(self) -> String { \"#{self.describe} #{self.describe}\" }
}
trait Other {
  fn area(self) -> Int
  fn describe(self) -> String
}
impl Describe for Shape {
  fn describe(self) -> String {
    match self {
      Circle(r) => \"circle #{r}\",
      Rect(w, h) => \"rect #{w}x#{h}\",
      Dot => \"dot\",
    }
  }
}
impl Shape {
  fn area(self) -> Int {
    match self { Circle(r) => 3 * r * r, Rect(w, h) => w * h, Dot => 0 }
  }
  fn unit() -> Shape { Rect(1, 1) }
}
impl Other for Shape {
  fn area(self) -> Int { -1 }
}
impl Small {
  fn sum(self) -> Int { self.x + self.y }
  fn moved(self, dx: Int, dy: Int) -> Point { Point { x: self.x + dx, y: self.y + dy } }
  fn apply(self, f: block(Int) -> Int) -> Point { Point { x: f(self.x), y: f(self.y) } }
}
impl Add for Point {
  fn add(self, other: Point) -> Point { Point { x: self.x + other.x, y: self.y + other.y } }
}
impl Neg for Point {
  fn neg(self) -> Point { Point { x: -self.x, y: -self.y } }
}
impl Index for Point {
  fn index(self, i: Int) -> Int { if i == 0 { self.x } else { self.y } }
}
impl Show for Point {
  fn show(self) -> String { \"<#{self.x}, #{self.y}>\" }
}
fn double(n: Int) -> Int { n * 2 }
fn area(s: Shape) -> Int { -2 }
fn half(n: Int) -> Result[Int, Odd(n: Int)] {
  if n % 2 == 0 { Ok(n / 2) } else { Err(Odd(n)) }
}
fn positive(n: Int) -> Option[Int] { if n > 0 { Some(n) } else { None } }
fn each(xs: List[Int], f: block(Int) -> ()) {
  for x in xs { f(x) }
}
fn map(xs: List[Int], f: block(Int) -> Int) -> List[Int] {
  var out = xs
  var i = 0
  for x in xs {
    out[i] = f(x)
    i += 1
  }
  out
}
fn twice(f: block() -> ()) { f()
  f() }
fn both(a: block() -> Int, n: Int, b: block() -> Int) -> Int { a() * 100 + n * 10 + b() }
fn first(xs: List[Int]) -> Int {
  each(xs) { |x| return x }
  0
}
fn fact(n: Int) -> Int { if n == 0 { 1 } else { n * fact(n - 1) } }
fn boom() -> Int { assert false, \"boom\"
  0 }
fn shout!(n: Int) -> Int { n * 1000 }
";

/// Checks function bodies that can use the declarations above.
#[track_caller]
fn check(cases: &[(&str, &str)]) {
    let mut wrong = String::new();
    for (body, expected) in cases {
        let src = format!("{PRELUDE}\nfn main() {{\n{body}\n}}");
        let found = show(run(&src));
        if found != *expected {
            wrong += &format!("{body}\n  expected {expected}\n  found    {found}\n");
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

#[test]
fn records() {
    check(&[
        ("Point { x: 1, y: 2 }", "Point { x: 1, y: 2 }"),
        // In declaration order, however they are written.
        ("Point { y: 2, x: 1 }", "Point { x: 1, y: 2 }"),
        ("let x = 5\nPoint { x, y: 0 }", "Point { x: 5, y: 0 }"),
        (
            "let p = Point { x: 1, y: 2 }\nPoint { ..p, y: 9 }",
            "Point { x: 1, y: 9 }",
        ),
        ("P { x: 1, y: 2 } == Point { x: 1, y: 2 }", "true"),
        ("Small { x: 1, y: 2 }.y", "2"),
        (
            "let p = Point { x: 1, y: 2 }\nlet l = Line { from: p, to: p }\nl.to.y",
            "2",
        ),
        (
            "Bag { items: [], run: |n| n + 1, full?: true }.full?",
            "true",
        ),
        ("Bag { items: [], run: |n| n + 1, full?: true }.run(4)", "5"),
        ("Point { x: 1 }", "PT1006 field `y` of Point is missing"),
        (
            "Point { x: 1, y: 2, z: 3 }",
            "PT1006 Point has no field `z`",
        ),
        (
            "Point { x: 1, y: 2, x: 3 }",
            "PT1006 field `x` is given twice",
        ),
        ("Nope { x: 1 }", "PT1001 unknown record type `Nope`"),
        ("Point { ..5, x: 1 }", "PT1003 expected Point, found Int"),
        (
            "Point { x: 1, y: 2 }.z",
            "PT1007 Point has no field or method `z`",
        ),
        ("5.nope(1)", "PT1007 Int has no field or method `nope`"),
        ("Point", "PT1003 `Point` is a type, not a value"),
    ]);
}

#[test]
fn field_assignment() {
    check(&[
        (
            "var p = Point { x: 1, y: 2 }\np.x = 9\np.y += 1\np",
            "Point { x: 9, y: 3 }",
        ),
        (
            "var p = Point { x: 1, y: 2 }\nlet q = p\np.x = 9\n(p.x, q.x)",
            "(9, 1)",
        ),
        (
            "let p = Point { x: 1, y: 2 }\nvar l = Line { from: p, to: p }\nl.from.x = 5\n(l.from.x, l.to.x, p.x)",
            "(5, 1, 1)",
        ),
        (
            "var b = Bag { items: [1, 2], run: |n| n, full?: false }\nb.items[1] *= 5\nb.full? = true\n(b.items, b.full?)",
            "([1, 10], true)",
        ),
        ("var ps = [Point { x: 1, y: 2 }]\nps[0].x = 7\nps[0].x", "7"),
        (
            "var p = Point { x: 1, y: 2 }\np += p\np",
            "Point { x: 2, y: 4 }",
        ),
        (
            "let p = Point { x: 1, y: 2 }\np.x = 1",
            "PT1503 cannot assign to `p`",
        ),
        (
            "var p = Point { x: 1, y: 2 }\np.z = 1",
            "PT1007 Point has no field `z`",
        ),
        ("var n = 1\nn.x = 1", "PT1007 Int has no field `x`"),
    ]);
}

#[test]
fn variants_and_tags() {
    check(&[
        ("Circle(2)", "Circle(2)"),
        ("Rect(h: 2, w: 1)", "Rect(1, 2)"),
        ("Rect(1, h: 2)", "Rect(1, 2)"),
        ("Dot", "Dot"),
        ("Some(1)", "Some(1)"),
        ("[None, Some(Err(Closed))]", "[None, Some(Err(Closed))]"),
        ("Timeout(after: 5)", "Timeout(5)"),
        ("UserId(5)", "UserId(5)"),
        ("UserId(5).raw + 1", "6"),
        ("UserId(5) == UserId(5)", "true"),
        ("Circle(1) == Dot", "false"),
        ("Closed == Closed", "true"),
        ("Closed == Timeout(1)", "false"),
        // Both can be in one union.
        ("Err(Dot) == Err(Closed)", "false"),
        ("Dot == None", "PT1003 cannot compare Shape with Option"),
        // Constructors are functions.
        ("let f = Circle\nf(3)", "Circle(3)"),
        ("3 |> Circle", "Circle(3)"),
        ("3 |> Timeout", "Timeout(3)"),
        ("Circle()", "PT1002 `Circle` needs 1 values, not 0"),
        ("Circle(1, 2)", "PT1002 too many arguments for `Circle`"),
        ("Rect(1, z: 2)", "PT1002 `Rect` has no parameter `z`"),
        ("Rect(1, w: 2)", "PT1002 parameter `w` is given twice"),
        ("Dot(1)", "PT1002 too many arguments for `Dot`"),
        ("Some(1) { 2 }", "PT1002 `Some` does not take a block"),
        ("Shape(1)", "PT1003 `Shape` is a type, not a value"),
    ]);
}

#[test]
fn matching() {
    check(&[
        ("match 2 { 1 => \"a\", 2 => \"b\", _ => \"c\" }", "\"b\""),
        ("match -1 { -1 => 1, _ => 2 }", "1"),
        ("match \"x\" { \"x\" => 1, _ => 2 }", "1"),
        ("match 5 { 1 | 5 => 1, _ => 2 }", "1"),
        ("match 5 { 1..5 => 1, 5..=9 => 2, _ => 3 }", "2"),
        ("match 1.5 { 1.0..2.0 => 1, _ => 2 }", "1"),
        ("match 0.0f / 0.0f { 0.0f..9.0f => 1, _ => 2 }", "2"),
        ("match Rect(1, 2) { Rect(w, _) => w, _ => 0 }", "1"),
        ("match Dot { Circle(_) => 1, Dot => 2, _ => 3 }", "2"),
        (
            "match Some(Ok(3)) { Some(Err(_)) => 0, Some(Ok(n)) => n, None => 1 }",
            "3",
        ),
        (
            "match Err(Timeout(3)) { Ok(_) => 0, Err(Closed) => 1, Err(Timeout(t)) => t }",
            "3",
        ),
        ("match (1, 2) { (2, a) => a, (a, b) => a * 10 + b }", "12"),
        ("match [] { [] => 1, [_, ..r] => 2 }", "1"),
        (
            "match [1, 2, 3] { [a] => [a], [a, ..rest] => rest, _ => [] }",
            "[2, 3]",
        ),
        ("match [1] { [a, ..rest] => rest, _ => [0] }", "[]"),
        (
            "match (Point { x: 1, y: 2 }) { Point { x: 0, y } => y, Point { x, y: b } => x * 10 + b }",
            "12",
        ),
        ("match UserId(4) { UserId(n) => n }", "4"),
        // The guard sees the names, and a failed guard goes on.
        (
            "match 5 { n if n > 9 => 1, n if n > 3 => n * 2, _ => 3 }",
            "10",
        ),
        // Alternatives may bind names, and leave nothing behind when they fail.
        ("match (1, 2) { (a, 1) | (1, a) => a, _ => 0 }", "2"),
        ("match (9, 1) { (a, 2) | (a, 1) => a, _ => 0 }", "9"),
        ("let a = 7\nmatch (1, 2) { (a, 3) => a, _ => a }", "7"),
        ("let n = 1\nmatch 5 { n => n }\nn", "1"),
        (
            "var t = 0\nfor x in [1, 2, 3] { match x { 2 => continue, _ => { t += x } } }\nt",
            "4",
        ),
        ("match 3 { 3 => return 8, _ => 0 }\n1", "8"),
        ("match Dot { Circle(r) => r }", "PT1101 no arm matches Dot"),
        ("match 5 { n if false => n }", "PT1101 no arm matches 5"),
        (
            "let Some(x) = None",
            "PT1101 this pattern does not match None",
        ),
        ("let Point { x, y: b } = Point { x: 1, y: 2 }\nx + b", "3"),
        (
            "match 1 { \"a\" => 1, _ => 2 }",
            "PT1003 cannot compare Int with String",
        ),
        (
            "match 1 { Some(a) => a, _ => 2 }",
            "PT1003 expected a value for `Some`, found Int",
        ),
        (
            "match Rect(1, 2) { Rect(a) => a, _ => 2 }",
            "PT1002 `Rect` has 2 fields, but this pattern has 1",
        ),
        (
            "match (Point { x: 1, y: 2 }) { Point { z } => z }",
            "PT1007 Point has no field `z`",
        ),
        (
            "match 1 { Point { x } => x }",
            "PT1003 expected Point, found Int",
        ),
        (
            "match 1 { [] => 1, _ => 2 }",
            "PT1003 expected a List, found Int",
        ),
    ]);
}

#[test]
fn question_mark() {
    check(&[
        ("(half(8))?", "4"),
        ("half(8)? + 1", "5"),
        ("half(7)? + boom()", "Err(Odd(7))"),
        ("positive(3)? + 1", "4"),
        ("positive(0)? + boom()", "None"),
        ("let a = half(8)\na? + 1", "5"),
        ("let a = half(7)\na? + 1", "Err(Odd(7))"),
        ("8.half? + 1", "5"),
        ("7.half? + 1", "Err(Odd(7))"),
        ("8.half()?.half?", "2"),
        ("for n in [8, 7, 6] { half(n)? }", "Err(Odd(7))"),
        // It leaves the closure, not the function around it.
        ("let f = |n| half(n)? + 1\n(f(7), f(8))", "(Err(Odd(7)), 5)"),
        ("5?", "PT1003 expected a Result or an Option, found Int"),
        (
            "Closed?",
            "PT1003 expected a Result or an Option, found Closed",
        ),
        (
            "let n = 5\nn?",
            "PT1003 expected a Result or an Option, found Int",
        ),
        ("nope?", "PT1001 unknown name `nope?`"),
    ]);
}

#[test]
fn closures() {
    check(&[
        ("let f = |x| x + 1\nf(2)", "3"),
        ("let f = || 5\nf()", "5"),
        ("let f = fn(a: Int, b: Int) -> Int { a - b }\nf(5, 2)", "3"),
        ("(|x| x * 2)(4)", "8"),
        ("4 |> |x| x * 2", "8"),
        // Captured by value, when it is created.
        ("var n = 1\nlet f = || n\nn = 2\n(f(), n)", "(1, 2)"),
        ("let add = |a| |b| a + b\nadd(1)(2)", "3"),
        ("let n = 1\nlet f = |n| n * 10\nf(5) + n", "51"),
        (
            "let f = || { var t = 0\nfor i in 1..4 { t += i }\nt }\nf()",
            "6",
        ),
        (
            "let f = |x| { if x > 0 { return 1 }\n2 }\n(f(1), f(0))",
            "(1, 2)",
        ),
        ("let f = |n| fact(n)\nf(5)", "120"),
        ("let f = double\nlet g = |x| f(x) + 1\ng(5)", "11"),
        ("let g = |x| \"#{x}!\"\ng(5)", "\"5!\""),
        ("let o = Ok(1)\nlet f = || o? + 1\nf()", "2"),
        (
            "let p = Point { x: 1, y: 2 }\nlet f = || Point { ..p, x: 5 }\nf().sum",
            "7",
        ),
        ("let x = 3\nlet f = || Point { x, y: x }\nf().sum", "6"),
        // The closure keeps a copy, which it cannot change.
        (
            "var n = 1\nlet f = || { n = 2 }\nf()",
            "PT1503 cannot assign to `n`",
        ),
        (
            "let f = |n| if n == 0 { 0 } else { f(n - 1) }\nf(1)",
            "PT1001 unknown name `f`",
        ),
        (
            "let f = |x| x\nf()",
            "PT1002 this closure takes 1 arguments, not 0",
        ),
        (
            "let f = |x| x\nf(x: 1)",
            "PT1002 this closure takes arguments by position only",
        ),
        (
            "let f = |x| x\nf(1) { 2 }",
            "PT1002 a closure does not take a block",
        ),
        (
            "let f = || { break }\nfor x in [1] { f() }",
            "PT1005 there is no loop here",
        ),
        (
            "let f = |x| x\nf == f",
            "PT1003 values of type function cannot be compared",
        ),
    ]);
}

#[test]
fn trailing_blocks() {
    check(&[
        ("map([1, 2]) { |x| x * 10 }", "[10, 20]"),
        ("[1, 2].map { |x| x * 10 }", "[10, 20]"),
        // They change the caller's variables.
        ("var t = 0\n[1, 2, 3].each { |x| t += x }\nt", "6"),
        (
            "var t = 0\n[1, 2].each { |x| [10, 20].each { |y| t += x * y } }\nt",
            "90",
        ),
        // They see the variables of where they are written, not of `map`,
        // which has an `i`, an `x`, and an `out` of its own.
        (
            "let i = 7\nlet out = 100\nmap([1, 2]) { |x| x + i + out }",
            "[108, 109]",
        ),
        ("let i = 7\nmap([1]) { |x| i }", "[7]"),
        // A variable declared inside is gone afterwards.
        ("twice { let z = 1 }\nz", "PT1001 unknown name `z`"),
        ("let x = 1\n[5].each { |x| x }\nx", "1"),
        // A block in a block that its function calls while scopes are open.
        (
            "var log = 0\ntwice { let a = 1\n twice { log = log * 10 + a } }\nlog",
            "1111",
        ),
        (
            "var n = 0\ntwice { n += 1\n if n == 1 { let q = 5 } }\nn",
            "2",
        ),
        ("both(|| 1, 2) { 3 }", "123"),
        ("both(n: 2, b: || 3) { 1 }", "123"),
        // A closure may be given where a block is expected.
        ("[1, 2].map(|x| x + 1)", "[2, 3]"),
        ("[1, 2].map(double)", "[2, 4]"),
        ("[1, 2].map(Some)", "[Some(1), Some(2)]"),
        ("[1, 2, 3] |> map { |x| -x }", "[-1, -2, -3]"),
        // `return` leaves the function that the block is written in.
        (
            "[1, 2, 3].each { |x| if x == 2 { return x * 10 } }\n0",
            "20",
        ),
        ("first([4, 5]) + first([])", "4"),
        ("twice { [1].each { |x| return 5 } }\n0", "5"),
        ("let f = || { twice { return 5 }\n0 }\nf() + 1", "6"),
        ("[2, 3].map { |n| half(n)? }", "Err(Odd(3))"),
        ("[2, 4].map { |n| half(n)? }", "[1, 2]"),
        (
            "for i in [1, 2] { twice { break } }",
            "PT1005 there is no loop here",
        ),
        ("[1].each { |x| continue }", "PT1005 there is no loop here"),
        ("var n = 0\ntwice { while true { n += 1\n break } }\nn", "2"),
        (
            "[1].each { 5 }",
            "PT1002 this block takes 0 arguments, not 1",
        ),
        (
            "[1].each { |a, b| 5 }",
            "PT1002 this block takes 2 arguments, not 1",
        ),
        ("double(1) { 2 }", "PT1002 `double` does not take a block"),
        (
            "both(|| 1, 2, || 3) { 4 }",
            "PT1002 `both` does not take a block",
        ),
        ("[1].each", "PT1002 `each` needs an argument for `f`"),
    ]);
}

/// The example of `spec/04-effects.md`.
#[test]
fn retry() {
    let src = "
fn retry[T, E](times: Int where self > 0, body: block() -> Result[T, E]) -> Result[T, E] {
  var n = 1
  while true {
    match body() {
      Ok(v) => return Ok(v),
      Err(e) if n < times => { n += 1 },
      Err(e) => return Err(e),
    }
  }
}
fn attempt(successful: Int, tries: Int) -> Result[(Int, Int), Failed] {
  var made = 0
  let got = retry(tries) {
    made += 1
    if made >= successful { Ok(made * 10) } else { Err(Failed(made)) }
  }?
  Ok((got, made))
}
fn main() { [attempt(1, 3), attempt(3, 3), attempt(4, 3)] }";
    assert_eq!(show(run(src)), "[Ok((10, 1)), Ok((30, 3)), Err(Failed(3))]");
}

/// A block can only be called.
#[test]
fn blocks_do_not_escape() {
    for (body, expected) in [
        ("f()", "7"),
        ("twice { f() }\n1", "1"),
        ("let g = f", "PT2011"),
        ("f", "PT2011"),
        ("[f]", "PT2011"),
        ("return f", "PT2011"),
        ("keep(f)", "PT2011"),
        ("let g = || f()\ng()", "PT2011"),
        ("let g = || f\ng()", "PT2011"),
        // A parameter of the same name is not the block.
        ("let g = |f| f()\ng(|| 3)", "3"),
        ("let g = || { let f = 4\n f }\ng()", "4"),
        ("f(1)", "PT1002"),
        ("f(x: 1)", "PT1002"),
        ("f() { 1 }", "PT1002"),
    ] {
        let src = format!(
            "fn twice(g: block() -> ()) {{ g()
               g() }}
             fn keep(f: block() -> Int) {{
               {body}
             }}
             fn main() {{ keep {{ 7 }} }}"
        );
        let shown = show(run(&src));
        assert!(shown.starts_with(expected), "{body}: {shown}");
    }
}

#[test]
fn methods() {
    check(&[
        ("Circle(2).describe", "\"circle 2\""),
        ("Circle(2).describe()", "\"circle 2\""),
        ("Dot.twice", "\"dot dot\""),
        ("Point { x: 1, y: 2 }.moved(1, dy: 2).sum", "6"),
        // An inherent method comes before a trait's, and before a function.
        ("Circle(2).area", "12"),
        ("area(Circle(2))", "-2"),
        // A function, with the receiver first.
        ("5.double", "10"),
        ("5.double.double()", "20"),
        ("5 |> double", "10"),
        ("let triple = |n| n * 3\n5.triple", "15"),
        // Something else of that name is not in the way.
        ("let double = 1\n5.double + double", "11"),
        ("Shape.unit()", "Rect(1, 1)"),
        ("Shape.area(Dot)", "0"),
        ("1 |> Point { x: 1, y: 2 }.moved(5)", "Point { x: 2, y: 7 }"),
        (
            "5 |> Bag { items: [], run: double, full?: false }.run",
            "10",
        ),
        ("5.double(1)", "PT1002 too many arguments for `double`"),
        ("[1].area", "-2"),
        ("Shape.nope()", "PT1003 `Shape` is a type, not a value"),
    ]);
}

#[test]
fn operators_of_types() {
    check(&[
        (
            "Point { x: 1, y: 2 } + Point { x: 3, y: 4 }",
            "Point { x: 4, y: 6 }",
        ),
        ("-Point { x: 1, y: 2 }", "Point { x: -1, y: -2 }"),
        ("Point { x: 1, y: 2 }[1]", "2"),
        ("\"#{Point { x: 1, y: 2 }}\"", "\"<1, 2>\""),
        ("\"#{Dot} #{Some(1)}\"", "\"Dot Some(1)\""),
        (
            "Point { x: 1, y: 2 } * 2",
            "PT1003 cannot apply `*` to Point and Int",
        ),
        ("Dot + Dot", "PT1003 cannot apply `+` to Shape and Shape"),
    ]);
}

#[test]
fn bang_methods() {
    check(&[
        ("var n = 5\nn.double!\nn", "10"),
        ("var n = 5\nn.double!()", "()"),
        (
            "var p = Point { x: 1, y: 2 }\np.moved!(1, 1)\np",
            "Point { x: 2, y: 3 }",
        ),
        (
            "var p = Point { x: 1, y: 2 }\np.x.double!\np",
            "Point { x: 2, y: 2 }",
        ),
        ("var xs = [1, 2]\nxs[1].double!\nxs", "[1, 4]"),
        ("var xs = [1, 2]\nlet ys = xs\nxs[1].double!\nys", "[1, 2]"),
        ("var xs = [1, 2]\nxs.map! { |x| x + 5 }\nxs", "[6, 7]"),
        // The block sees the variable as it was.
        ("var xs = [1, 2]\nxs.map! { |x| x + xs[1] }\nxs", "[3, 4]"),
        (
            "var p = Point { x: 1, y: 2 }\np.apply! { |n| n * p.y }\np",
            "Point { x: 2, y: 4 }",
        ),
        (
            "var xs = [2, 3]\nxs.map! { |n| half(n)? }\n0",
            "Err(Odd(3))",
        ),
        // The index is evaluated once.
        (
            "var xs = [1, 2]\nvar n = 0\nxs[{ n += 1\n0 }].double!\n(xs, n)",
            "([2, 2], 1)",
        ),
        // A real function of that name is not changed into anything.
        ("5.shout!", "5000"),
        ("let n = 5\nn.shout!()", "5000"),
        ("let n = 5\nn.double!", "PT1502 cannot change `n`"),
        ("5.double!", "PT1502 `double!` needs a variable to change"),
        (
            "double(5).double!",
            "PT1502 `double!` needs a variable to change",
        ),
        ("double.double!", "PT1502 `double` is not a variable"),
        (
            "var n = 5\nn.nope!",
            "PT1007 Int has no field or method `nope`",
        ),
        (
            "var p = Point { x: 1, y: 2 }\np.z.double!",
            "PT1007 Point has no field `z`",
        ),
        ("nope.double!", "PT1001 unknown name `nope`"),
    ]);
}

/// The variable is the only owner while a method changes it.
#[test]
fn bang_methods_do_not_copy() {
    let mut interp = Interp::new();
    let mut variable = crate::Value::list(vec![crate::Value::int(1)]);
    let result = interp.change(&mut variable, &[], |_, old| {
        let crate::Value::List(items) = &old else {
            panic!("a list")
        };
        assert_eq!(std::rc::Rc::strong_count(items), 1);
        Ok(old)
    });
    assert!(result.is_ok());
}

#[test]
fn order_of_evaluation() {
    for (main, expected) in [
        ("fail(1).add(fail(2))", "one"),
        ("P { b: fail(1), a: fail(2) }", "one"),
        ("P { ..fail(1), a: fail(2) }", "one"),
        ("Some(fail(1)).nope(fail(2))", "one"),
        ("match fail(1) { n if fail(2) == 1 => 1, _ => 2 }", "one"),
        ("fail(1) |> Some(1).add(fail(2))", "one"),
        ("var xs = [1]\nxs[fail(1)].add!(fail(2))", "one"),
        // The arguments come before looking for the method.
        ("5.nope(fail(1))", "one"),
    ] {
        let src = format!(
            "type P = {{ a: Int, b: Int }}
             fn fail(n: Int) -> Int {{
               if n == 1 {{ assert false, \"one\" }} else {{ assert false, \"two\" }}
               n
             }}
             fn add(a: Int, b: Int) -> Int {{ a }}
             fn main() {{ {main} }}"
        );
        let expected = format!("PT4002 assertion failed: {expected}");
        assert_eq!(show(run(&src)), expected, "{main}");
    }
}

/// `return` must not leave a constant for the function that uses it.
#[test]
fn constants_do_not_return() {
    for value in ["{ return 1 }", "None?", "{ break }"] {
        let src = format!("const C: Int = {value}\nfn main() {{ for x in [1] {{ C }} }}");
        assert!(show(run(&src)).starts_with("PT1005"), "{value}");
    }
}

/// Everything is put back after leaving blocks, closures, and methods early.
#[test]
fn state_survives() {
    let src = format!(
        "{PRELUDE}
fn in_block() {{ let a = 1
  [1].each {{ |x| let b = 2
    twice {{ boom() }} }} }}
fn in_closure() {{ let f = || boom()
  f() }}
fn in_bang() {{ var xs = [1]
  xs.map! {{ |x| boom() }} }}
fn in_match() {{ match 1 {{ n => boom() }} }}
fn returns() -> Int {{ twice {{ [1].each {{ |x| return 3 }} }}
  0 }}"
    );
    let mut interp = load(&src);
    let nowhere = Span::point(FileId(0), 0);
    for _ in 0..3 {
        for name in ["in_block", "in_closure", "in_bang", "in_match"] {
            assert!(interp.call(name, vec![], nowhere).is_err(), "{name}");
        }
        let value = interp.call("returns", vec![], nowhere).expect("returns");
        assert_eq!(debug(&value), "3");
        assert_eq!(interp.frames.len(), 1);
        assert_eq!((interp.current, interp.depth), (0, 0));
    }
}

/// A panic lists the calls in progress, including the one that runs the block.
#[test]
fn traces_include_blocks() {
    let src = format!("{PRELUDE}\nfn main() {{ [1].each {{ |x| boom() }} }}");
    let panic = run(&src).expect_err("fails");
    let names: Vec<&str> = panic.trace.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["boom", "each", "main"]);
}

/// See the test of the same purpose in `tests`: these shapes use other parts of
/// the interpreter for each level.
#[test]
fn deep_programs_fit_in_the_stack() {
    let shown = with_stack(|| {
        let programs = [
            "fn main() { run { main() } }",
            "fn main() { run { run { run { main() } } } }",
            "fn main() { let f = || main()\n f() }",
            "fn main() { 1.call }",
            "fn main() { var n = 1\n n.call! }",
            "fn main() { var n = 1\n n.keep! { main() } }",
            "fn main() { match 1 { n => match n { 1 => main(), _ => 0 } } }",
            "fn main() { match 1 { n if main() => 1, _ => 2 } }",
            "fn main() { Box { v: main() } }",
            "fn main() { Box { ..main(), v: 1 } }",
            "fn main() { Some(main()) }",
            "fn main() { Some(main())? }",
            "fn main() { -Box { v: 1 } }",
            "fn main() { Box { v: 1 } + Box { v: 1 } }",
            "fn main() { \"#{Box { v: 1 }}\" }",
            "fn main() { Box { v: 1 }[0] }",
            "fn main() { 1 |> 2.next }",
            "fn main() { let Some(x) = main() }",
            "fn main() { var b = Box { v: 1 }\n b.v = main() }",
            "fn main() { var b = Box { v: 1 }\n b += main() }",
        ];
        let prelude = "
             type Box = { v: Int }
             impl Neg for Box { fn neg(self) -> Int { main() } }
             impl Add for Box { fn add(self, b: Int) -> Int { main() } }
             impl Show for Box { fn show(self) -> Int { main() } }
             impl Index for Box { fn index(self, i: Int) -> Int { main() } }
             fn run(f: block() -> ()) { f() }
             fn keep(n: Int, f: block() -> Int) -> Int { f() }
             fn next(n: Int, m: Int) -> Int { main() }
             fn call(n: Int) -> Int { main() }\n";
        programs.map(|p| (p, show(run(&format!("{prelude}{}", p.trim_start())))))
    });
    for (program, shown) in shown {
        assert_eq!(shown, "PT4006 recursion is too deep", "{program}");
    }
}
