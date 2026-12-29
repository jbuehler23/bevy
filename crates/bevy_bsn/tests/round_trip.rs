//! Parses and prints generated scenes.

use bevy_bsn::{parse_stream::ParseStream, span::Span, types::BsnRoot};

const COMMENT_MARK: &str = "note";

struct Generator {
    state: u64,
    text: String,
    comments: usize,
}

impl Generator {
    fn new(seed: u64) -> Self {
        Self {
            state: seed,
            text: String::new(),
            comments: 0,
        }
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
        (value ^ (value >> 31)) % limit
    }

    fn pick<'a>(&mut self, options: &[&'a str]) -> &'a str {
        options[self.below(options.len() as u64) as usize]
    }

    fn token(&mut self, token: &str) {
        self.gap();
        self.text.push_str(token);
    }

    fn gap(&mut self) {
        self.text.push(' ');
        if self.below(4) == 0 {
            self.text.push('\n');
        }
        while self.below(10) == 0 {
            self.comments += 1;
            let (open, close) = match self.below(4) {
                0 => ("//", "\n"),
                1 => ("/* two\n lines ", " */"),
                _ => ("/*", "*/"),
            };
            let number = self.comments;
            self.text
                .push_str(&format!("{open}{COMMENT_MARK}{number}{close}"));
            if self.below(3) == 0 {
                self.text.push('\n');
            }
        }
    }

    fn scene(&mut self, depth: u64) {
        let mut after_unit_type = false;
        for _ in 0..self.below(5) {
            let kind = self.below(8);
            match kind {
                0 => {
                    self.token("#");
                    self.ident();
                }
                1 => {
                    self.token(":");
                    self.string();
                }
                2 | 3 if depth > 0 => {
                    self.path(!after_unit_type);
                    self.token("[");
                    for _ in 0..self.below(4) {
                        self.scene(depth - 1);
                        self.token("--");
                    }
                    self.scene(depth - 1);
                    self.token("]");
                }
                _ => {
                    self.path(!after_unit_type);
                    after_unit_type = !self.fields(depth);
                    continue;
                }
            }
            after_unit_type = false;
        }
    }

    fn path(&mut self, allow_leading_colon: bool) {
        if allow_leading_colon && self.below(6) == 0 {
            self.token("::");
        }
        self.ident();
        for _ in 0..self.below(3) {
            self.token("::");
            self.ident();
        }
    }

    fn ident(&mut self) {
        let ident = self.pick(&[
            "A",
            "Transform",
            "trueish",
            "falsey",
            "_x1",
            "e5",
            "long_name",
        ]);
        self.token(ident);
    }

    fn fields(&mut self, depth: u64) -> bool {
        match self.below(3) {
            0 => {
                self.comma_separated("{", "}", |generator| {
                    generator.ident();
                    generator.token(":");
                    generator.value(depth);
                });
                true
            }
            1 => {
                self.comma_separated("(", ")", |generator| generator.value(depth));
                true
            }
            _ => false,
        }
    }

    fn comma_separated(&mut self, open: &str, close: &str, item: impl Fn(&mut Self)) {
        self.token(open);
        let count = self.below(5);
        for index in 0..count {
            item(self);
            if index + 1 < count || self.below(2) == 0 {
                self.token(",");
            }
        }
        self.token(close);
    }

    fn value(&mut self, depth: u64) {
        match self.below(if depth > 0 { 8 } else { 5 }) {
            0 => {
                let value = f64::from_bits(self.below(u64::MAX));
                if value.is_finite() {
                    self.token(&format!("{value:?}"));
                } else {
                    self.token("-1e5");
                }
            }
            1 => {
                let value = self.pick(&["0.1", "-.5", "3.", "1E-3", "-0.0"]);
                self.token(value);
            }
            2 => {
                let value = self.below(u64::MAX) as i64 >> self.below(64);
                self.token(&value.to_string());
            }
            3 => {
                let value = self.pick(&["true", "false", "0xff", "-0x1"]);
                self.token(value);
            }
            4 => self.string(),
            5 => self.comma_separated("[", "]", |generator| generator.value(depth - 1)),
            _ => {
                self.path(false);
                self.fields(depth - 1);
            }
        }
    }

    fn string(&mut self) {
        let mut string = String::from("\"");
        for _ in 0..self.below(6) {
            string.push_str(self.pick(&[
                "a",
                " ",
                "\\n",
                "\\\"",
                "\\\\",
                "\\x1b",
                "\\q",
                "\n",
                "//",
                "/*",
                "\u{e9}",
                "\u{1f600}",
            ]));
        }
        string.push('"');
        self.token(&string);
    }
}

fn parse(text: &str) -> BsnRoot {
    ParseStream::from(Span::from(text))
        .parse::<BsnRoot>()
        .unwrap_or_else(|error| panic!("{error}\n{text}"))
}

#[test]
fn printed_scenes_parse_to_equal_scenes() {
    let mut comments = 0;
    for seed in 0..1_000 {
        let mut generator = Generator::new(seed);
        generator.scene(3);
        generator.gap();
        comments += generator.comments;

        let root = parse(&generator.text);
        let printed = root.to_text().unwrap();
        let parsed_again = parse(&printed);
        assert_eq!(
            parsed_again, root,
            "seed {seed}\n{}\nprinted as\n{printed}",
            generator.text
        );
        assert_eq!(parsed_again.to_text().unwrap(), printed, "seed {seed}");
        assert_eq!(
            printed.matches(COMMENT_MARK).count(),
            generator.comments,
            "seed {seed} lost a comment\n{}\nprinted as\n{printed}",
            generator.text
        );
    }
    assert!(comments > 0);
}
