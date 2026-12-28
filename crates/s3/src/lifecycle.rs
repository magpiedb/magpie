//! The look at the bucket's lifecycle rules before a writer uses the log row (`row.rs`).
//!
//! A fence of the row must stay for ever: a create with `If-None-Match: *` works again on a deleted key, and a paused old
//! writer could then answer writes that nobody reads. Magpie never deletes a fence. A lifecycle rule of the bucket's owner
//! could: it expires objects by age. So a start with `Ack::Bucket` reads the rules
//! (`GetBucketLifecycleConfiguration`, the right `s3:GetLifecycleConfiguration`) and is refused when an enabled rule can
//! expire or move an object under `<prefix>/cluster/`.
//!
//! Fine are: rules that are off, rules for another prefix, `AbortIncompleteMultipartUpload`, rules for noncurrent
//! versions (a fence is never written over or deleted, so it never becomes one), and `ExpiredObjectDeleteMarker`. A rule
//! with a filter by tag or size counts as matching.

use std::time::Duration;

use crate::plant;
use object_store::aws::AmazonS3;
use object_store::client::{ClientOptions, HttpConnector, HttpRequest, HttpRequestBody, ReqwestConnector};
use object_store::path::Path as Key;
use object_store::signer::{SignedUrlOptions, Signer};

/// What the bucket said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// No enabled rule can expire or move an object of the row.
    Fine,
    /// A rule can. The text names it.
    Refused(String),
    /// The bucket does not tell (no right, or an answer that is not known): the HTTP status.
    NotTold(u16),
}

/// The texts between `<tag>` and `</tag>`. (The document is flat enough: no tag that is asked for is inside itself.)
fn inner<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    xml.split(open.as_str()).skip(1).filter_map(|rest| rest.split_once(close.as_str()).map(|(text, _)| text)).collect()
}

/// The verdict of a `LifecycleConfiguration` document for the objects under `folder` (`<prefix>/cluster/`). A document in
/// another form (a service that is not Amazon S3 can have its own) is `NotTold`: nobody knows then what its rules delete.
fn judge(xml: &str, folder: &str) -> Verdict {
    let text = |xml: &str, tag: &str| inner(xml, tag).first().map_or(String::new(), |s| s.trim().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"));
    let rules = inner(xml, "Rule");
    let known = xml.contains("LifecycleConfiguration") && xml.matches("<Rule").count() == rules.len() && rules.iter().all(|r| ["Enabled", "Disabled"].contains(&text(r, "Status").as_str()));
    if !known && !plant("any-lifecycle-form") {
        return Verdict::NotTold(200);
    }
    for rule in rules {
        let prefix = text(rule, "Prefix"); // in its `Filter`, or (the old form) in the rule; none: every object
        let expires = inner(rule, "Expiration").iter().any(|e| e.contains("<Days>") || e.contains("<Date>"));
        let moves = !inner(rule, "Transition").is_empty();
        let matches = folder.starts_with(&prefix) || prefix.starts_with(folder);
        if text(rule, "Status") == "Enabled" && matches && (expires || moves) {
            return Verdict::Refused(format!(
                "the lifecycle rule {:?} of the bucket {} (prefix {prefix:?}), and that covers {folder:?}, where the log of --s3-ack bucket is. An object of it that is gone too early could lose writes. Give the rule a prefix that leaves {folder:?} out, or turn it off",
                text(rule, "ID"),
                if expires { "deletes objects by age" } else { "moves objects to another storage class" },
            ));
        }
    }
    Verdict::Fine
}

/// One question to the bucket. `Err`: no answer, or one that says "later" (a fixed text). `folder`: `judge`.
pub(crate) async fn ask(s3: &AmazonS3, folder: &str) -> Result<Verdict, String> {
    let mut req = HttpRequest::new(HttpRequestBody::empty());
    let limit = Duration::from_secs(10);
    // The client signs the address of the bucket itself: the endpoint, the style of the address and the keys are its own.
    let (bucket, question) = (Key::default(), SignedUrlOptions::default().with_query([("lifecycle", "")]));
    let signed = tokio::time::timeout(limit, s3.signed_url_opts(req.method().clone(), &bucket, limit * 6, &question));
    let url = signed.await.map_err(|_| "no credentials in time")?.map_err(|_| "no credentials, or no address of the bucket")?;
    *req.uri_mut() = url.as_str().parse().map_err(|_| "no address of the bucket")?;
    let client = ReqwestConnector::default().connect(&ClientOptions::new().with_allow_http(url.scheme() == "http")).map_err(|_| "no HTTP client")?;
    let (head, body) = tokio::time::timeout(limit, client.execute(req)).await.map_err(|_| "no answer in time")?.map_err(|_| "no connection, or no answer")?.into_parts();
    let status = head.status.as_u16();
    let body = tokio::time::timeout(limit, body.bytes()).await.map_err(|_| "no answer in time")?.map_err(|_| "the connection broke")?;
    let body = String::from_utf8_lossy(&body);
    Ok(match status {
        200 => judge(&body, folder),
        404 if body.contains("NoSuchLifecycleConfiguration") => Verdict::Fine,
        429 | 500.. => return Err(format!("HTTP {status}")),
        _ => Verdict::NotTold(status),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str, status: &str, filter: &str, action: &str) -> String {
        format!("<Rule><ID>{id}</ID><Status>{status}</Status>{filter}{action}</Rule>")
    }

    #[test]
    fn only_an_enabled_rule_that_can_reach_the_log_is_refused() {
        let days = "<Expiration><Days>30</Days></Expiration>";
        let judge = |rules: &[String]| super::judge(&format!("<?xml version=\"1.0\"?><LifecycleConfiguration>{}</LifecycleConfiguration>", rules.concat()), "team/a/cluster/");
        let refused = |r: String| matches!(judge(&[r]), Verdict::Refused(_));
        let at = |p: &str| format!("<Filter><Prefix>{p}</Prefix></Filter>");
        // It can reach the log: every object, a prefix above it, a part of a name, one inside it, the old form.
        for filter in ["", "<Filter></Filter>", "<Filter/>", "<Prefix></Prefix>", "<Prefix>team/</Prefix>", &at("team/a/"), &at("team/a/clu"), &at("team/a/cluster/wal/"), &at("team/a/cluster/wal/0000"), "<Filter><And><Prefix>team/a</Prefix><Tag><Key>k</Key><Value>v</Value></Tag></And></Filter>", "<Filter><Tag><Key>k</Key><Value>v</Value></Tag></Filter>", "<Filter><ObjectSizeGreaterThan>1</ObjectSizeGreaterThan></Filter>"] {
            assert!(refused(rule("old", "Enabled", filter, days)), "{filter}");
            assert!(!refused(rule("old", "Disabled", filter, days)), "{filter} is off");
        }
        for action in ["<Expiration><Date>2030-01-01T00:00:00Z</Date></Expiration>", "<Transition><Days>1</Days><StorageClass>GLACIER</StorageClass></Transition>"] {
            assert!(refused(rule("old", "Enabled", "", action)), "{action}");
        }
        // It cannot: another prefix, unfinished uploads, noncurrent versions, delete markers.
        for prefix in ["team/b/", "team/a/seg/", "team/a/manifest/", "logs/"] {
            assert!(!refused(rule("old", "Enabled", &at(prefix), days)), "{prefix}");
        }
        for action in ["<AbortIncompleteMultipartUpload><DaysAfterInitiation>1</DaysAfterInitiation></AbortIncompleteMultipartUpload>", "<NoncurrentVersionExpiration><NoncurrentDays>1</NoncurrentDays></NoncurrentVersionExpiration>", "<Expiration><ExpiredObjectDeleteMarker>true</ExpiredObjectDeleteMarker></Expiration>"] {
            assert!(!refused(rule("old", "Enabled", "", action)), "{action}");
        }
        // One bad rule after good ones; its name is in the text.
        let Verdict::Refused(why) = judge(&[rule("a", "Enabled", &at("logs/"), days), rule("b &amp; c", "Enabled", "", days)]) else { panic!("not refused") };
        assert!(why.contains("\"b & c\"") && why.contains("team/a/cluster/"), "{why}");
        assert_eq!(judge(&[]), Verdict::Fine);
    }

    /// "I do not understand the rules" is not "no rule can delete the log".
    #[test]
    fn rules_in_a_form_that_is_not_known_are_not_fine() {
        let gcs = "<?xml version=\"1.0\"?><LifecycleConfiguration><Rule><Action><Delete/></Action><Condition><Age>30</Age></Condition></Rule></LifecycleConfiguration>";
        let attribute = "<LifecycleConfiguration><Rule a=\"b\"><Status>Enabled</Status><Expiration><Days>1</Days></Expiration></Rule></LifecycleConfiguration>";
        for other in [gcs, attribute, "", "{\"rules\": []}", "<html>welcome</html>"] {
            assert_eq!(judge(other, "team/a/cluster/"), Verdict::NotTold(200), "{other}");
        }
        assert_eq!(judge("<LifecycleConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"/>", "team/a/cluster/"), Verdict::Fine);
    }
}
