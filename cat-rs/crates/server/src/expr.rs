//! 算术与比较表达式，用于自定义业务指标和自定义告警条件。
//! 引用写作 `${#应用#,#指标#,#count#}`（原版写法）或裸标识符。
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(f64),
    /// `${...}` 里按逗号拆开的字段，或单个标识符。
    Ref(Vec<String>),
    Not(Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
}

const LEVELS: [&[&str]; 6] = [&["||"], &["&&"], &["==", "!="], &[">=", "<=", ">", "<"], &["+", "-"], &["*", "/"]];

struct Parser<'a> {
    rest: &'a str,
    depth: u32,
}

impl Expr {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 2000 {
            return Err("表达式过长".into());
        }
        let mut p = Parser { rest: text, depth: 0 };
        let e = p.binary(0)?;
        if !p.rest.trim().is_empty() {
            return Err(format!("表达式无法解析: {}", p.rest));
        }
        Ok(e)
    }

    pub fn refs(&self) -> Vec<&[String]> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a [String]>) {
        match self {
            Self::Num(_) => {}
            Self::Ref(r) => out.push(r),
            Self::Not(e) => e.collect(out),
            Self::Bin(_, a, b) => {
                a.collect(out);
                b.collect(out);
            }
        }
    }

    /// 除以 0 的结果是 0。比较结果为 1 或 0。
    pub fn eval(&self, get: &dyn Fn(&[String]) -> f64) -> f64 {
        let truth = |b: bool| if b { 1.0 } else { 0.0 };
        match self {
            Self::Num(n) => *n,
            Self::Ref(r) => get(r),
            Self::Not(e) => truth(e.eval(get) == 0.0),
            Self::Bin(op, a, b) => {
                let (a, b) = (a.eval(get), b.eval(get));
                match *op {
                    "||" => truth(a != 0.0 || b != 0.0),
                    "&&" => truth(a != 0.0 && b != 0.0),
                    "==" => truth(a == b),
                    "!=" => truth(a != b),
                    ">=" => truth(a >= b),
                    "<=" => truth(a <= b),
                    ">" => truth(a > b),
                    "<" => truth(a < b),
                    "+" => a + b,
                    "-" => a - b,
                    "*" => a * b,
                    _ if b == 0.0 => 0.0,
                    _ => a / b,
                }
            }
        }
    }
}

impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        match self.rest.trim_start().strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn word(&mut self, ok: impl Fn(char) -> bool) -> &str {
        let s = self.rest.trim_start();
        let end = s.find(|c| !ok(c)).unwrap_or(s.len());
        self.rest = &s[end..];
        &s[..end]
    }

    fn binary(&mut self, level: usize) -> Result<Expr, String> {
        if level == LEVELS.len() {
            self.depth += 1;
            if self.depth > 64 {
                return Err("表达式嵌套过深".into());
            }
            let e = self.atom();
            self.depth -= 1;
            return e;
        }
        let mut left = self.binary(level + 1)?;
        while let Some(op) = LEVELS[level].iter().copied().find(|op| self.eat(op)) {
            left = Expr::Bin(op, Box::new(left), Box::new(self.binary(level + 1)?));
        }
        Ok(left)
    }

    fn atom(&mut self) -> Result<Expr, String> {
        if self.eat("(") {
            let e = self.binary(0)?;
            return if self.eat(")") { Ok(e) } else { Err("表达式缺少右括号".into()) };
        }
        if self.eat("!") {
            return Ok(Expr::Not(Box::new(self.binary(LEVELS.len())?)));
        }
        if self.eat("-") {
            return Ok(Expr::Bin("-", Box::new(Expr::Num(0.0)), Box::new(self.binary(LEVELS.len())?)));
        }
        if self.eat("${") {
            let (body, rest) = self.rest.split_once('}').ok_or("表达式缺少 }")?;
            let fields: Vec<String> = body.split(',').map(|f| f.trim().trim_matches('#').to_owned()).collect();
            if fields.len() != 3 || !matches!(fields[2].as_str(), "count" | "sum" | "avg") {
                return Err("指标引用的格式是 ${#应用#,#指标#,#count|sum|avg#}".into());
            }
            self.rest = rest;
            return Ok(Expr::Ref(fields));
        }
        if self.rest.trim_start().starts_with(|c: char| c.is_alphabetic() || c == '_') {
            return Ok(Expr::Ref(vec![self.word(|c| c.is_alphanumeric() || c == '_').to_owned()]));
        }
        let at = self.rest.trim_start();
        let n = self.word(|c| c.is_ascii_digit() || c == '.').to_owned();
        n.parse().map(Expr::Num).map_err(|_| format!("表达式无法解析: {at}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_expressions() {
        let e = Expr::parse("${#a#,#x#,#count#} / (${#a#,#y#,#count#} + 5) * 100").unwrap();
        assert_eq!(e.refs().len(), 2);
        assert_eq!(e.eval(&|_| 5.0), 50.0);
        let c = Expr::parse("last > avg * 2 && !(max < 10) || -1 > 0").unwrap();
        assert_eq!(c.eval(&|r| if r[0] == "avg" { 1.0 } else { 20.0 }), 1.0);
        assert_eq!(Expr::parse("1/0").unwrap().eval(&|_| 0.0), 0.0);
        for bad in ["", "1 +", "(1", "${a}", "2 3"] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
        assert!(Expr::parse(&"(".repeat(500)).is_err());
    }
}
