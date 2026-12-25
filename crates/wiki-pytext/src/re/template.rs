//! Replacement templates for `Pattern.sub`, as CPython's `parse_template` reads them.

use crate::re::InvalidReplacementError;
use crate::re::Pattern;
use crate::re::token;
use crate::re::token::GroupRef;
use crate::re::token::NumericEscape;
use crate::re::token::Token;
use crate::re::token::Tokenizer;

#[derive(Debug)]
pub(super) enum Piece {
    Text(String),
    Group(usize),
}

pub(super) fn parse(text: &str, pattern: &Pattern) -> Result<Vec<Piece>, InvalidReplacementError> {
    let mut source = Tokenizer::new(text)?;
    let mut pieces = Vec::new();
    let mut literal = String::new();
    while let Some(token) = source.get()? {
        let (group, offset) = match token {
            Token::Char(c) => {
                literal.push(c);
                continue;
            }
            Token::Escape('g') => {
                if !source.eat('<')? {
                    return Err(source.error("missing <", 0).into());
                }
                let (reference, offset) = source.group_reference('>')?;
                let group = match reference {
                    GroupRef::Number(number) => number,
                    GroupRef::Name(name) => pattern.group_index(name).ok_or_else(|| {
                        InvalidReplacementError::UnknownGroup {
                            name: name.to_owned(),
                        }
                    })?,
                };
                (group, offset)
            }
            Token::Escape(first @ '0'..='9') => match source.numeric_escape(first)? {
                NumericEscape::Octal(c) => {
                    literal.push(c);
                    continue;
                }
                NumericEscape::Group { number, digits } => (number, digits),
            },
            Token::Escape(escaped) => {
                match token::control(escaped) {
                    Some(c) => literal.push(c),
                    None if escaped.is_ascii_alphabetic() => {
                        return Err(source.error(format!("bad escape \\{escaped}"), 2).into());
                    }
                    None => {
                        literal.push('\\');
                        literal.push(escaped);
                    }
                }
                continue;
            }
        };
        if group > pattern.groups() {
            return Err(source
                .error(format!("invalid group reference {group}"), offset)
                .into());
        }
        if !literal.is_empty() {
            pieces.push(Piece::Text(std::mem::take(&mut literal)));
        }
        pieces.push(Piece::Group(group));
    }
    if !literal.is_empty() {
        pieces.push(Piece::Text(literal));
    }
    Ok(pieces)
}
