use super::*;

impl AstBuilder<'_> {
    pub(super) fn format_expr(&mut self, span: Span, items: &[SExpr]) -> Option<Expr> {
        let Some(template) = items.get(1) else {
            self.error(span, "`format` expects a literal template");
            return None;
        };
        let SExprKind::String(bytes) = &template.kind else {
            self.error(template.span, "`format` template must be a string literal");
            return None;
        };
        let locations = self.literal_locations(template.span, bytes.len());
        let mut parts = vec![Vec::new()];
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            match byte {
                b'{' if bytes.get(index + 1) == Some(&b'{') => {
                    parts.last_mut()?.push(b'{');
                    index += 2;
                }
                b'{' if bytes.get(index + 1) == Some(&b'}') => {
                    parts.push(Vec::new());
                    index += 2;
                }
                b'{' => {
                    if let Some(close) = bytes[index + 1..].iter().position(|byte| *byte == b'}') {
                        self.error(
                            locations[index].join(locations[index + close + 1]),
                            "`format` supports only empty `{}` holes",
                        );
                    } else {
                        self.error(locations[index], "unmatched `{` in `format` template");
                    }
                    return None;
                }
                b'}' if bytes.get(index + 1) == Some(&b'}') => {
                    parts.last_mut()?.push(b'}');
                    index += 2;
                }
                b'}' => {
                    self.error(locations[index], "unmatched `}` in `format` template");
                    return None;
                }
                byte => {
                    parts.last_mut()?.push(byte);
                    index += 1;
                }
            }
        }
        let holes = parts.len() - 1;
        let supplied = items.len() - 2;
        if holes != supplied {
            let location = items.get(holes + 2).map_or(template.span, |arg| arg.span);
            self.error(
                location,
                format!(
                    "`format` template has {holes} holes, but {supplied} arguments were supplied"
                ),
            );
            return None;
        }
        let args = items[2..]
            .iter()
            .map(|item| self.expr(item))
            .collect::<Option<Vec<_>>>()?;
        Some(Expr {
            kind: ExprKind::Format { parts, args },
            span,
        })
    }

    /// Only templates need per-byte positions. Reconstruct them from the
    /// already validated literal spelling, rather than enlarging every token.
    fn literal_locations(&self, span: Span, decoded_len: usize) -> Vec<Span> {
        let Some(raw) = self
            .source
            .and_then(|source| source.get(span.start..span.end))
        else {
            return vec![span; decoded_len];
        };
        let mut locations = Vec::with_capacity(decoded_len);
        let mut index = 1;
        let mut line = span.line;
        let mut column = span.column + 1;
        while index + 1 < raw.len() {
            let start = index;
            let first = raw.as_bytes()[index];
            let (width, decoded) = if first == b'\\' {
                (
                    if raw.as_bytes().get(index + 1) == Some(&b'x') {
                        4
                    } else {
                        2
                    },
                    1,
                )
            } else {
                let width = raw[index..].chars().next().map_or(1, char::len_utf8);
                (width, width)
            };
            let location = Span {
                start: span.start + start,
                end: span.start + start + width,
                line,
                column,
            };
            locations.extend(std::iter::repeat_n(location, decoded));
            if first == b'\n' {
                line += 1;
                column = 1;
            } else {
                column += if first == b'\\' { width } else { 1 };
            }
            index += width;
        }
        if locations.len() != decoded_len {
            return vec![span; decoded_len];
        }
        locations
    }
}
