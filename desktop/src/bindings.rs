pub enum Control {
    Label {
        id: &'static str,
        label: &'static str,
        value: Option<&'static str>,
    },
    Meter {
        id: &'static str,
        label: &'static str,
        used: &'static str,
        left: &'static str,
    },
    Button {
        id: &'static str,
        label: &'static str,
        enabled: Option<&'static str>,
        shortcut: Option<&'static str>,
    },
    Input {
        id: &'static str,
        label: &'static str,
        numeric: bool,
    },
    List {
        id: &'static str,
        label: &'static str,
        items: &'static str,
        selected: &'static str,
        rows: usize,
    },
}

impl Control {
    pub fn id(&self) -> &'static str {
        match self {
            Self::Label { id, .. }
            | Self::Meter { id, .. }
            | Self::Button { id, .. }
            | Self::Input { id, .. }
            | Self::List { id, .. } => id,
        }
    }
}

pub enum Field<'a> {
    Number(i64),
    Flag(bool),
    Text(&'a str),
}

pub enum Payload {
    Unit,
    Number(i64),
    Text(String),
}

pub type Replacement =
    fn(&[i64], i64, Option<u128>, usize, i64) -> Result<(i64, u128), &'static str>;

pub trait Snapshot: Sized {
    fn snapshot(&self) -> Result<Self, &'static str>;
}

impl Snapshot for String {
    fn snapshot(&self) -> Result<Self, &'static str> {
        let mut copy = String::new();
        copy.try_reserve_exact(self.len()).map_err(|_| "E_ALLOC")?;
        copy.push_str(self);
        Ok(copy)
    }
}

impl Snapshot for i64 {
    fn snapshot(&self) -> Result<Self, &'static str> {
        Ok(*self)
    }
}

impl<T: Snapshot> Snapshot for Vec<T> {
    fn snapshot(&self) -> Result<Self, &'static str> {
        let mut copy = Vec::new();
        copy.try_reserve_exact(self.len()).map_err(|_| "E_ALLOC")?;
        for item in self {
            copy.push(item.snapshot()?);
        }
        Ok(copy)
    }
}

pub fn selection(data: &[i64], selected: i64) -> Result<usize, &'static str> {
    usize::try_from(selected)
        .ok()
        .filter(|&i| i < data.len())
        .ok_or("E_RANGE")
}

pub fn meter_total(used: i64, left: i64) -> Result<i64, &'static str> {
    if used < 0 || left < 0 {
        return Err("E_RANGE");
    }
    used.checked_add(left).ok_or("E_ARITH")
}
