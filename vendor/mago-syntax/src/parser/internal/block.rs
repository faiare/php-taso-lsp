use crate::T;
use crate::cst::cst::Block;
use crate::cst::sequence::Sequence;
use crate::error::ParseError;
use crate::parser::Parser;
use mago_allocator::prelude::*;

impl<'arena, A> Parser<'_, 'arena, A>
where
    A: Arena,
{
    pub(crate) fn parse_block(&mut self) -> Result<Block<'arena>, ParseError> {
        let left_brace = self.stream.eat_span(T!["{"])?;
        let mut statements = self.new_vec();

        loop {
            match self.stream.peek_kind(0)? {
                Some(T!["}"]) => break,
                // 書きかけのブロック: 可視性の修飾子は文の先頭に来ないので、閉じ括弧が欠けている
                Some(T!["public" | "protected" | "private"]) if self.recovery_end.is_some() => {
                    let token = self.stream.lookahead(0)?;
                    let error = self.stream.unexpected(token, &[T!["}"]]);
                    self.push_recovered_error(error);
                    let right_brace = self.empty_span();
                    return Ok(Block { left_brace, statements: Sequence::new(statements), right_brace });
                }
                Some(_) => {
                    let position_before = self.stream.current_position();
                    match self.parse_statement() {
                        Ok(statement) => statements.push(statement),
                        Err(err) => self.errors.push(err),
                    }
                    // Forward-progress guard: prevent an infinite loop if statement parsing didn't advance.
                    if self.stream.current_position() == position_before
                        && let Ok(Some(token)) = self.stream.lookahead(0)
                    {
                        if token.kind == T!["}"] {
                            break;
                        }
                        self.errors.push(self.stream.unexpected(Some(token), &[]));
                        let _ = self.stream.consume();
                    }
                }
                None => {
                    if self.recovery_end.is_some() {
                        break;
                    }

                    // EOF without closing brace
                    return Err(self.stream.unexpected(None, &[T!["}"]]));
                }
            }
        }

        let right_brace = self.parse_closing_span(T!["}"])?;

        Ok(Block { left_brace, statements: Sequence::new(statements), right_brace })
    }
}
