# One planted bug in crates/core/src/group.rs (argv[1]: its name), for results/anu53/plant.sh. Run from the repo root.
import sys
p = 'crates/core/src/group.rs'
s = open(p).read()
plants = {
    'tie_order': ('by_value.then((a.1, a.2).cmp(&(b.1, b.2)))', 'by_value.then((b.1, b.2).cmp(&(a.1, a.2)))'),
    'merge_drops_b': ('                out.accs.add_from(out.keys.len() - 1, &mut b_accs, j);\n', ''),
    'none_first': ('(x, y) => y.is_some().cmp(&x.is_some()), // no value last\n                    };\n                    by_value', '(x, y) => x.is_some().cmp(&y.is_some()),\n                    };\n                    by_value'),
    'missing_last': [('''    if let Some(s) = missing {
        run.keys.push((GroupKey::Missing, None));
        run.accs.take_from(&mut accs, s as usize);
    }
    let sorted''', '''    let sorted'''),
        ('if !found || run.keys.len() != ords.len() {', 'if !found {'),
        ('''    for &(_, s) in &order {
        run.accs.take_from(&mut accs, s as usize);
    }
''', '''    for &(_, s) in &order {
        run.accs.take_from(&mut accs, s as usize);
    }
    if let Some(s) = missing {
        run.keys.push((GroupKey::Missing, None));
        run.accs.take_from(&mut accs, s as usize);
    }
''')],
    'ords_unsorted': ('''        v.sort_unstable();
        v
    };''', '''        v
    };'''),
    'cut_by_index': ('let at: Vec<usize> = cuts.iter().map(|c| run.keys.partition_point(|k| k < c)).collect();',
                     'let at: Vec<usize> = (0..cuts.len()).map(|p| run.len() * (p + 1) / (cuts.len() + 1)).collect();'),
}
pl = plants[sys.argv[1]]
for old, new in (pl if isinstance(pl, list) else [pl]):
    assert s.count(old) == 1, (sys.argv[1], old[:60])
    s = s.replace(old, new)
open(p, 'w').write(s)
