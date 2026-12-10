use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VdfNode {
    Value(String),
    Object(BTreeMap<String, VdfNode>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VdfError;

pub fn parse(source: &str) -> Result<VdfNode, VdfError> {
    let mut parser = Parser {
        source,
        position: 0,
    };
    parser.parse_root().map(VdfNode::Object)
}

enum Token {
    Text(String),
    OpenBrace,
    CloseBrace,
}

struct Parser<'a> {
    source: &'a str,
    position: usize,
}

impl Parser<'_> {
    fn parse_root(&mut self) -> Result<BTreeMap<String, VdfNode>, VdfError> {
        let mut entries = BTreeMap::new();
        loop {
            match self.next_token()? {
                None => return Ok(entries),
                Some(Token::Text(key)) => {
                    let Some(token) = self.next_token()? else {
                        return Err(VdfError);
                    };
                    match token {
                        Token::Text(value) => {
                            entries.insert(key, VdfNode::Value(value));
                        }
                        Token::OpenBrace => {
                            entries.insert(key, VdfNode::Object(self.parse_object()?));
                        }
                        Token::CloseBrace => return Err(VdfError),
                    }
                }
                Some(Token::OpenBrace | Token::CloseBrace) => return Err(VdfError),
            }
        }
    }

    fn parse_object(&mut self) -> Result<BTreeMap<String, VdfNode>, VdfError> {
        let mut entries = BTreeMap::new();
        loop {
            match self.next_token()? {
                None => return Err(VdfError),
                Some(Token::CloseBrace) => return Ok(entries),
                Some(Token::Text(key)) => {
                    let Some(token) = self.next_token()? else {
                        return Err(VdfError);
                    };
                    match token {
                        Token::Text(value) => {
                            entries.insert(key, VdfNode::Value(value));
                        }
                        Token::OpenBrace => {
                            entries.insert(key, VdfNode::Object(self.parse_object()?));
                        }
                        Token::CloseBrace => return Err(VdfError),
                    }
                }
                Some(Token::OpenBrace) => return Err(VdfError),
            }
        }
    }

    fn next_token(&mut self) -> Result<Option<Token>, VdfError> {
        self.skip_ignored();
        let rest = &self.source[self.position..];
        let Some(first) = rest.chars().next() else {
            return Ok(None);
        };
        match first {
            '{' => {
                self.position += 1;
                Ok(Some(Token::OpenBrace))
            }
            '}' => {
                self.position += 1;
                Ok(Some(Token::CloseBrace))
            }
            '"' => {
                self.position += 1;
                self.quoted_token().map(|value| Some(Token::Text(value)))
            }
            _ => {
                let end = rest
                    .find(|character: char| {
                        character.is_whitespace()
                            || character == '{'
                            || character == '}'
                            || character == '"'
                    })
                    .unwrap_or(rest.len());
                if end == 0 {
                    return Err(VdfError);
                }
                let value = rest[..end].to_owned();
                self.position += end;
                Ok(Some(Token::Text(value)))
            }
        }
    }

    fn quoted_token(&mut self) -> Result<String, VdfError> {
        let mut value = String::new();
        loop {
            let rest = &self.source[self.position..];
            let Some(character) = rest.chars().next() else {
                return Err(VdfError);
            };
            self.position += character.len_utf8();
            match character {
                '"' => return Ok(value),
                '\\' => {
                    let Some(escaped) = self.source[self.position..].chars().next() else {
                        return Err(VdfError);
                    };
                    self.position += escaped.len_utf8();
                    match escaped {
                        'n' => value.push('\n'),
                        'r' => value.push('\r'),
                        't' => value.push('\t'),
                        other => value.push(other),
                    }
                }
                other => value.push(other),
            }
        }
    }

    fn skip_ignored(&mut self) {
        loop {
            let rest = &self.source[self.position..];
            let trimmed = rest.trim_start();
            self.position += rest.len() - trimmed.len();
            if trimmed.starts_with("//") {
                let end = trimmed.find('\n').unwrap_or(trimmed.len());
                self.position += end;
                continue;
            }
            break;
        }
    }
}
