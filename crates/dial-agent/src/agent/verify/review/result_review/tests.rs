use super::*;

#[test]
fn a_sample_keeps_the_first_lines_and_the_rare_layouts() {
    // Two format comments share a layout, so rarity alone would hide the unit.
    let mut log = vec!["# station: birch".to_owned(), "# unit: F".to_owned()];
    log.extend((0..20).map(|n| format!("req=r{n} msg=\"ok\" status=200")));
    log[14] = "req=r12 msg=\"saw status=500\" status=200".into();
    let text = log.join("\n");
    let shown = sample("app.log", &text, false).unwrap();
    assert!(shown.contains("2: # unit: F\n"), "{shown}");
    assert!(
        shown.contains("15: req=r12 msg=\"saw status=500\""),
        "{shown}"
    );
    assert!(shown.ends_with("(6 of 22 lines shown)"), "{shown}");
    let cut = sample("app.log", &format!("{text}\nreq=r20 ms"), true).unwrap();
    assert!(!cut.contains("req=r20"), "{cut}");
    assert!(cut.ends_with("(6 of more than 22 lines shown)"), "{cut}");
    assert!(sample("empty.log", "", false).is_none());
}

#[test]
fn a_verdict_is_the_last_json_line_and_must_name_its_problem() {
    let wrong =
        "Rules…\n{\"wrong\": true, \"record\": \"r7\", \"problem\": \"takes the quoted status\"}\n";
    assert_eq!(
        parse(wrong).unwrap().unwrap().problem,
        "takes the quoted status"
    );
    assert_eq!(parse("ok\n```\n{\"wrong\": false}\n```").unwrap(), None);
    for unusable in ["looks right", "{\"wrong\": true}", ""] {
        assert!(parse(unusable).is_err(), "{unusable:?}");
    }
}

#[test]
fn only_code_that_uses_the_flagged_input_tests_a_finding() {
    let record = r#"req=a msg="saw status=500" status=200"#;
    let open = |quoted: &str| {
        let evidence = Evidence {
            text: String::new(),
            inputs: vec![
                ("logs/day.log".into(), format!("{record}\n")),
                ("codes.csv".into(), "code,name\n".into()),
            ],
        };
        let mut review = ResultReview::default();
        assert_eq!(review.status(), "not_run");
        review.started();
        let verdict = parse(&json!({"wrong":true,"record":quoted,"problem":"quoted status","counterexample":"expected 200, got 500"}).to_string());
        let message = review.settle(verdict, &evidence).unwrap();
        assert_eq!(review.status(), "unresolved");
        assert!(
            message["content"]
                .as_str()
                .unwrap()
                .contains("expected 200, got 500")
        );
        assert!(
            message["content"]
                .as_str()
                .unwrap()
                .contains("quoted status")
        );
        review
    };
    let numbered = format!("7: {record}");
    let outputs = ["failed.txt".to_owned()];
    let inline = format!("assert parse('{record}') == 200");
    let escaped = r#"python3 -c "assert parse('req=a msg=\"saw status=500\" status=200') == 200""#;
    let printed = format!("echo '{record}'; test -s failed.txt");
    for (code, tested) in [
        (
            "assert count('logs/day.log') == int(open('failed.txt').read())",
            true,
        ),
        (inline.as_str(), true),
        (escaped, true),
        ("true", false),
        ("cat logs/day.log failed.txt", false),
        ("head logs/day.log", false),
        ("assert count('logs/day.log') == 0", false),
        (
            "assert count('logs/other.log') == read('failed.txt')",
            false,
        ),
        ("assert count('codes.csv') == read('failed.txt')", false),
        ("echo logs/day.log; test -s failed.txt", false),
        (printed.as_str(), false),
        ("printf x > logs/day.log; test -s failed.txt", false),
    ] {
        let mut review = open(&numbered);
        assert!(review.note().contains("quoted status"));
        review.observe(code, &outputs, None);
        assert_eq!(review.note().is_empty(), tested, "{code}");
        assert_eq!(review.has_untested(), !tested, "{code}");
    }
    // For a rule without a verbatim record, any sampled input can be compared with the result.
    let mut review = open("dates are UTC");
    review.observe("head codes.csv", &outputs, None);
    assert!(review.has_untested());
    let mut output = ToolOutput::ok(String::new());
    let code = "dial.check('codes.csv vs failed.txt', actual == expected)";
    for path in ["codes.csv", "failed.txt"] {
        output
            .execution
            .eval_reads
            .insert(path.into(), String::new());
        assert!(review.has_untested());
        review.observe(code, &outputs, Some(&output));
    }
    assert_eq!(review.status(), "tested");
}

#[test]
fn a_failed_review_is_not_a_clean_verdict() {
    let evidence = Evidence {
        text: String::new(),
        inputs: vec![],
    };
    for (reply, status) in [
        ("malformed", "skipped"),
        (r#"{"wrong":false}"#, "no_finding"),
    ] {
        let mut review = ResultReview::default();
        review.started();
        assert!(review.settle(parse(reply), &evidence).is_none());
        assert_eq!(review.status(), status);
        assert!(!review.has_untested());
    }
}

#[test]
fn the_reviewer_sees_commands_and_output_but_not_the_models_reasoning() {
    let messages = [
        json!({"role":"user","content":"count them"}),
        json!({"role":"assistant","content":"The status is always last.","tool_calls":[
            {"id":"1","function":{"name":"bash","arguments":"{\"command\":\"a = 1\\nprint(a)\"}"}}
        ]}),
        json!({"role":"tool","tool_call_id":"1","content":"1"}),
    ];
    let work = recorded_work(&messages);
    assert_eq!(work, "### bash\ncommand:\na = 1\nprint(a)\n--- output\n1");
}

#[test]
fn only_a_different_reading_of_every_input_is_a_recount() {
    let outputs = ["summary.csv".to_owned()];
    // The benchmark's `log-summary-date-ranges` check, ending with its comparison.
    let recount = r#"set -e
exp=$(mktemp)
for s in ERROR INFO; do
  n=0
  for f in logs/*.log; do
    c=$(grep -cE "^[0-9-]{10} [0-9:]{8} \\[$s\\] " $f || true); n=$((n+c))
  done
  echo total,$s,$n >> $exp
done
diff $exp summary.csv"#;
    assert!(!checks::exit_status_masked(recount));
    let producer = r#"rx=re.compile(r'^(\d{4}-\d\d-\d\d) \S+ \[([^\]]+)\] '); open('/app/summary.csv','w'); ('ERROR','INFO')"#;
    let independent = |command: &str, inputs: &[&str], work: &[&str]| {
        let work: Vec<String> = work.iter().map(|code| (*code).to_owned()).collect();
        recount::reading(command, inputs, &outputs)
            .is_some_and(|reading| recount::unshared(&reading, &work, &outputs))
    };
    assert!(independent(recount, &["logs"], &[producer]));
    let one = |pattern: &str| {
        format!("test \"$(grep -c {pattern} logs/a.log)\" = \"$(cat summary.csv)\"")
    };
    assert!(independent(
        &one("'^[A-Z]* failed'"),
        &["logs"],
        &[producer]
    ));

    // The producing code isn't on record, another input is unread, or a pattern is reused.
    assert!(!independent(recount, &["logs"], &[]));
    assert!(!independent(recount, &["logs"], &["python3 gen.py"]));
    assert!(!independent(recount, &["logs", "codes.csv"], &[producer]));
    for (pattern, work) in [
        ("'status=5'", "grep -c 'status=5' logs/a.log > summary.csv"),
        (
            "'status=5..$'",
            "re.findall(r'status=(\\d+)', t); 'summary.csv'",
        ),
        ("ERROR", producer),
        ("'^[0-9]* '", "grep -c '^[0-9]* ' logs/a.log > summary.csv"),
    ] {
        assert!(!independent(&one(pattern), &["logs"], &[work]), "{pattern}");
    }
    for command in [
        "test -s summary.csv && test -d logs",
        "grep -q '^total ' summary.csv && test -d logs",
        "grep -c '^total ' logs/a.log; test -s other.csv",
        "grep -c '^total ' logs/a.log > summary.csv; test -s summary.csv",
        "test \"$(grep -c \"$s\" logs/a.log)\" = \"$(cat summary.csv)\"",
        "test \"$(grep -c -f rules logs/a.log)\" = \"$(cat summary.csv)\"",
        "python3 check.py logs/a.log summary.csv && grep -q '^total ' logs/a.log",
        "echo '^total ' logs summary.csv",
    ] {
        assert!(!independent(command, &["logs"], &[producer]), "{command}");
    }
}

#[test]
fn field_reads_recount_only_when_the_producer_matched_text() {
    let outputs = ["summary.csv".to_owned()];
    let independent = |command: &str, work: &str| {
        recount::reading(command, &["logs"], &outputs)
            .is_some_and(|reading| recount::unshared(&reading, &[work.to_owned()], &outputs))
    };
    let by_regex = r#"re.match(r'^(\S+) \S+ \[(\w+)\]', line); open('summary.csv','w')"#;
    let by_field = "line.split()[2]; open('summary.csv','w')";
    let awk = "awk '$3==\"[X]\"{n++} END{print n+0}' logs/a.log | diff - summary.csv";
    let python = "python3 - <<'E'\nimport csv,glob\nwant=list(csv.reader(open('summary.csv')))\ngot=[l.split()[2] for f in glob.glob('logs/*.log') for l in open(f)]\nassert got==want\nE";
    let piped = "set -e\nt=$(mktemp)\ntrap 'rm -f \"$t\"' EXIT\nfor f in logs/*.log; do files=\"$files $f\"; done\ncat $files | grep -cE '^[0-9-]{10} ' > \"$t\"\ndiff \"$t\" summary.csv";
    for command in [awk, python, piped] {
        assert!(independent(command, by_regex), "{command}");
    }
    // Both pick fields by position, so both can misread the same line.
    for command in [awk, python] {
        assert!(!independent(command, by_field), "{command}");
    }
    for command in [
        "awk '{print $3 > \"summary.csv\"}' logs/a.log; diff x summary.csv",
        "awk -f count.awk logs/a.log | diff - summary.csv",
        "python3 count.py logs summary.csv",
        "python3 - <<'E'\nfrom gen import count\nassert count('logs').split()==open('summary.csv').read()\nE",
        "python3 - <<'E'\nopen('summary.csv','w').write(open('logs/a').read().split()[2])\nassert True\nE",
        "python3 - <<'E'\nprint(open('logs/a').read().split()[2], open('summary.csv').read())\nE",
        "sort logs/a.log | head -1 | grep -c '^[0-9-]* ' | diff - summary.csv",
    ] {
        assert!(!independent(command, by_regex), "{command}");
    }
}

/// The three checks from `log-summary-date-ranges` runs that recounted the logs by field but were
/// reviewed anyway, each with the code that wrote the result.
#[test]
fn recounts_seen_in_benchmark_runs_skip_the_review() {
    let outputs = ["summary.csv".to_owned()];
    let independent = |command: &str, work: &str| {
        let work = json!({"code": work}).to_string();
        recount::reading(command, &["logs"], &outputs)
            .is_some_and(|reading| recount::unshared(&reading, &[work], &outputs))
    };
    let python = r##"python3 - <<'E'
import csv,glob,os
r=list(csv.DictReader(open('summary.csv')))
assert len(r)==15
lo={'today':'2025-08-12','last_7_days':'2025-08-06','last_30_days':'2025-07-14','month_to_date':'2025-08-01','total':''}
for x in r:
    n=sum(l.split(' ',3)[2]=='[%s]'%x['severity'] for f in glob.glob('logs/*.log') if x['period']=='total' or lo[x['period']]<=os.path.basename(f)[:10]<='2025-08-12' for l in open(f))
    assert n==int(x['count']),(x,n)
print('15 rows match')
E"##;
    let shell = r##"cd /app/logs && fail=0
for spec in today:2025-08-12 last_7_days:2025-08-06 last_30_days:2025-07-14 month_to_date:2025-08-01 total:0000-00-00; do
 p=${spec%:*}; s=${spec#*:}; end=2025-08-12; [ $p = total ] && end=9999-99-99
 for v in ERROR WARNING INFO; do
  n=$(awk -v s=$s -v e=$end -v v="[$v]" '{d=substr(FILENAME,1,10)} d>=s && d<=e && $3==v{n++} END{print n+0}' *.log)
  grep -qx "$p,$v,$n" ../summary.csv || { echo "MISMATCH $p $v $n"; fail=1; }
 done
done
cat ../summary.csv; [ $(wc -l < ../summary.csv) = 16 ] && [ $fail = 0 ]"##;
    let awk = r##"set -e
cat summary.csv
# independent recount with awk: level = third field, date = filename
awk 'BEGIN{n=split("today:2025-08-12 last_7_days:2025-08-06 last_30_days:2025-07-14 month_to_date:2025-08-01 total:0000-00-00",P," ")}
FNR==1{f=FILENAME;sub(/.*\//,"",f);d=substr(f,1,10)}
$3~/^\[(ERROR|WARNING|INFO)\]$/{s=substr($3,2,length($3)-2);for(i=1;i<=n;i++){split(P[i],a,":");if(a[1]=="total"||(d>=a[2]&&d<="2025-08-12"))c[a[1]","s]++}}
END{print "period,severity,count";for(i=1;i<=n;i++){split(P[i],a,":");split("ERROR WARNING INFO",S," ");for(j=1;j<=3;j++)print a[1]","S[j]","c[a[1]","S[j]]+0}}' logs/*.log | diff - summary.csv && echo MATCH"##;
    let by_python = r##"import datetime as dt
T=dt.date(2025,8,12)
rows=[];bad=[];mism=[]
for f in fs:
    fd=dt.date.fromisoformat(f[:10])
    for l in open(os.path.join(d,f),encoding='utf-8'):
        m=re.match(r'(\d{4}-\d\d-\d\d) \d\d:\d\d:\d\d \[([A-Z]+)\] ',l)
        if not m: bad.append((f,l)); continue
        if m[1]!=f[:10]: mism.append((f,l))
        rows.append((fd,m[2]))
print(len(rows),len(bad),bad[:5],len(mism),mism[:3],fs[0][:10],fs[-1][:10],collections.Counter(s for _,s in rows))
periods=[('today',T),('last_7_days',T-dt.timedelta(6)),('last_30_days',T-dt.timedelta(29)),('month_to_date',T.replace(day=1)),('total',None)]
out='period,severity,count\n'
for n,start in periods:
    c=collections.Counter(s for x,s in rows if start is None or start<=x<=T)
    for s in ('ERROR','WARNING','INFO'): out+=f'{n},{s},{c[s]}\n'
open('/app/summary.csv','w').write(out)
print(out)"##;
    let by_shell = r##"import datetime as dt, csv
pat=re.compile(r'(\d{4}-\d\d-\d\d) \d\d:\d\d:\d\d \[([A-Z]+)\] ')
T=dt.date(2025,8,12)
starts={'today':T,'last_7_days':T-dt.timedelta(6),'last_30_days':T-dt.timedelta(29),'month_to_date':T.replace(day=1),'total':dt.date.min}
C=collections.Counter(); bad=[]; mism=0; future=0
for f in fs:
    fd=dt.date.fromisoformat(f[:10]); future+=fd>T
    for l in open(os.path.join(d,f)).read().splitlines():
        m=pat.match(l)
        if not m: bad.append((f,l)); continue
        mism+=m[1]!=f[:10]
        for p,s in starts.items():
            if p=='total' or s<=fd<=T: C[p,m[2]]+=1
print('bad',len(bad),bad[:5],'mismatch',mism,'future files',future,starts)
with open('/app/summary.csv','w',newline='') as o:
    w=csv.writer(o,lineterminator='\n'); w.writerow(['period','severity','count'])
    for p in starts:
        for s in ['ERROR','WARNING','INFO']: w.writerow([p,s,C[p,s]])"##;
    let by_awk = r##"import datetime as dt, csv
pat=re.compile(r'(\d{4}-\d\d-\d\d) \d\d:\d\d:\d\d \[([A-Z]+)\] ')
ms=[(f,pat.match(l),l) for f,l in lines]
print('unmatched',sum(m is None for f,m,l in ms),[l for f,m,l in ms if m is None][:5])
print('datemismatch',sum(m[1]!=f[:10] for f,m,l in ms if m))
print(collections.Counter(m[2] for f,m,l in ms if m))
print(fs[0][:10],fs[-1][:10])
today=dt.date(2025,8,12)
starts={'today':today,'last_7_days':today-dt.timedelta(6),'last_30_days':today-dt.timedelta(29),'month_to_date':today.replace(day=1),'total':dt.date.min}
rows=[]
for p,s in starts.items():
    c=collections.Counter(m[2] for f,m,l in ms if p=='total' or s<=dt.date.fromisoformat(f[:10])<=today)
    rows+=[(p,v,c[v]) for v in ('ERROR','WARNING','INFO')]
with open('/app/summary.csv','w',newline='') as o:
    w=csv.writer(o,lineterminator='\n'); w.writerow(['period','severity','count']); w.writerows(rows)
print(starts)"##;
    for (command, work) in [(python, by_python), (shell, by_shell), (awk, by_awk)] {
        assert!(!checks::exit_status_masked(command), "{command}");
        assert!(independent(command, work), "{command}");
        // The result came from the same field, so the check repeats any misreading.
        let same = format!("{work}\nline.split(' ')[2]");
        assert!(!independent(command, &same), "{command}");
    }
    // A search inside the field, or a row the check did not compute, proves nothing new.
    for (from, to) in [
        (r"/^\[(ERROR|WARNING|INFO)\]$/", "/ERROR|WARNING|INFO/"),
        (
            r"/^\[(ERROR|WARNING|INFO)\]$/",
            "/^.*(ERROR|WARNING|INFO).*$/",
        ),
        (r"/^\[(ERROR|WARNING|INFO)\]$/", "/^ERROR|INFO$/"),
        (r"$3~/^", r"$0~/^"),
    ] {
        assert!(awk.contains(from));
        assert!(!independent(&awk.replace(from, to), by_awk), "{to}");
    }
    for row in [
        "grep -q \"$p,$v,$n\"",
        "grep -qx '$p,$v,$n'",
        "grep -qx \"today,ERROR,370\"",
    ] {
        let changed = shell.replace("grep -qx \"$p,$v,$n\"", row);
        assert_ne!(changed, shell);
        assert!(!independent(&changed, by_shell), "{row}");
    }
}

/// The recount of a maximum-effort benchmark run, written as a shell function.
#[test]
fn a_recount_inside_a_called_function_skips_the_review() {
    let outputs = ["summary.csv".to_owned()];
    let independent = |command: &str, work: &str| {
        let work = json!({"code": work}).to_string();
        recount::reading(command, &["logs"], &outputs)
            .is_some_and(|reading| recount::unshared(&reading, &[work], &outputs))
    };
    let check = r##"set -euo pipefail
# Independent recount: awk on the third field (the bracketed level), dates taken from filenames.
recount() {
  echo "period,severity,count"
  for spec in today:2025-08-12 last_7_days:2025-08-06 last_30_days:2025-07-14 month_to_date:2025-08-01 total:0000-00-00; do
    period=${spec%%:*}; start=${spec#*:}
    for sev in ERROR WARNING INFO; do
      n=$(awk -v s="$start" -v sev="[$sev]" '
        { d = FILENAME; sub(/.*\//, "", d); d = substr(d, 1, 10) }
        d >= s && (s == "0000-00-00" || d <= "2025-08-12") && $3 == sev { c++ }
        END { print c + 0 }' logs/*.log)
      echo "$period,$sev,$n"
    done
  done
}
diff <(recount) summary.csv && echo "MATCH: $(wc -l < summary.csv) lines""##;
    let work = r##"import re, collections, pathlib

root = pathlib.Path('/app/logs')
entries = sorted(root.rglob('*'))
files = [p for p in entries if p.is_file()]
name_re = re.compile(r'^(\d{4}-\d{2}-\d{2})_(.+)\.log$')
print('entries', len(entries), 'files', len(files), 'non-matching names', [p.name for p in entries if not name_re.match(p.name)])
dates = sorted({name_re.match(p.name).group(1) for p in files})
print('dates', dates[0], '->', dates[-1], len(dates))
print('sources', collections.Counter(name_re.match(p.name).group(2) for p in files))

line_re = re.compile(r'^(\d{4}-\d{2}-\d{2}) \d{2}:\d{2}:\d{2} \[([A-Za-z]+)\] (.*)$')
levels = collections.Counter()
bad, date_mismatch, mentions = [], [], []
total = 0
for p in files:
    raw = p.read_bytes()
    text = raw.decode('utf-8')
    if b'\r' in raw or raw.startswith(b'\xef\xbb\xbf'):
        print('CR/BOM', p.name)
    for n, line in enumerate(text.split('\n'), 1):
        if line == '':
            continue
        total += 1
        m = line_re.match(line)
        if not m:
            bad.append((p.name, n, line)); continue
        levels[m.group(2)] += 1
        if m.group(1) != name_re.match(p.name).group(1):
            date_mismatch.append((p.name, n, line))
        if re.search(r'\b(ERROR|WARNING|INFO)\b', m.group(3), re.I):
            mentions.append((p.name, n, line))
print('lines', total)
print('levels', levels)
print('unmatched', len(bad), bad[:20])
print('line date != filename date', len(date_mismatch), date_mismatch[:10])
print('message mentions of a severity word', len(mentions))
for k, v in collections.Counter(re.sub(r'\d+', 'N', l.split('] ', 1)[1]) for _, _, l in mentions).most_common(20):
    print(v, k)
from datetime import date, timedelta

today = date(2025, 8, 12)
starts = {
    'today': today,
    'last_7_days': today - timedelta(days=6),
    'last_30_days': today - timedelta(days=29),
    'month_to_date': today.replace(day=1),
    'total': None,
}
severities = ('ERROR', 'WARNING', 'INFO')
counts = collections.Counter()
for p in files:
    day = date.fromisoformat(name_re.match(p.name).group(1))
    per_file = collections.Counter(line_re.match(l).group(2) for l in p.read_text().split('\n') if l)
    for period, start in starts.items():
        if start is None or start <= day <= today:
            for s in severities:
                counts[period, s] += per_file[s]

out = 'period,severity,count\n' + ''.join(f'{p},{s},{counts[p, s]}\n' for p in starts for s in severities)
pathlib.Path('/app/summary.csv').write_text(out)
print({k: str(v) for k, v in starts.items()})
print(out)"##;
    assert!(!checks::exit_status_masked(check));
    assert!(independent(check, work));
    // Splitting a line, unlike splitting into lines, reads fields as the check does.
    let fields = work.replace("line_re.match(l).group(2)", "l.split(' ')[2]");
    assert_ne!(fields, work);
    assert!(!independent(check, &fields));
    // The producer also cut text at `] `, so a check with its own separator may repeat that.
    let separated = check.replace("awk -v s=", "awk -F'] ' -v s=");
    assert_ne!(separated, check);
    assert!(!independent(&separated, work));
    for (from, to) in [
        (
            "diff <(recount) summary.csv",
            "diff expected.csv summary.csv",
        ),
        ("diff <(recount) summary.csv", "diff <(other) summary.csv"),
        ("  echo \"period,severity,count\"\n", "  ./recount.sh\n"),
        ("set -euo pipefail\n", "diff() { true; }\n"),
    ] {
        let changed = check.replacen(from, to, 1);
        assert_ne!(changed, check, "{from}");
        assert!(!independent(&changed, work), "{to}");
    }
}
