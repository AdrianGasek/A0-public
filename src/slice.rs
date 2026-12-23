use super::*;
use std::collections::VecDeque;

#[derive(Clone, Copy)]
pub enum Direction {
    Callers,
    Callees,
}

impl Program {
    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn slice(
        &self,
        name: &str,
        direction: Direction,
        depth: usize,
        bytes: usize,
    ) -> Result<String> {
        let start = self.resolve(name)?;
        let ids: BTreeMap<_, _> = self
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (&f.name, i))
            .collect();
        let mut queue = VecDeque::from([(start, 0)]);
        let mut seen = BTreeSet::from([start]);
        let mut nodes = Vec::new();
        while let Some((i, distance)) = queue.pop_front() {
            nodes.push((i, distance));
            if distance < depth {
                let mut visit = |next| {
                    if seen.insert(next) {
                        queue.push_back((next, distance + 1))
                    }
                };
                match direction {
                    Direction::Callers => self.callers[i].iter().copied().for_each(visit),
                    Direction::Callees => {
                        for callee in &self.funcs[i].calls {
                            visit(ids[callee]);
                        }
                    }
                }
            }
        }
        let mut response = json!({"revision":self.revision,"nodes":[],"omitted":seen.len()});
        let mut size = response.to_string().len() + 1;
        if size > bytes {
            return Err(json!({"code":"E_LIMIT","minimum_bytes":size}));
        }
        let mut included = 0;
        // Include the CLI newline and adjust for each digit lost in the omitted count.
        for (i, distance) in nodes {
            let f = &self.funcs[i];
            let params: Vec<_> = f.params.iter().map(|(id, t)| (id, t.name())).collect();
            let node = json!({"function":self.display_name(&f.name),"distance":distance,"params":params,"output":f.out.name(),"moves":f.moves});

            let omitted = seen.len() - included;
            size += node.to_string().len() + usize::from(included > 0);
            size -= omitted.to_string().len() - (omitted - 1).to_string().len();
            if size > bytes {
                break;
            }
            response["nodes"].as_array_mut().unwrap().push(node);
            included += 1;
        }
        response["omitted"] = json!(seen.len() - included);
        Ok(response.to_string())
    }
}
