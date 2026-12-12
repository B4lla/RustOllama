//! Policy and synthetic review projection only. No credentials, filesystem, vault,
//! broker, authorization, retention execution, backup creation or restore.
use crate::{Locale,Text};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum SecurityView {#[default] Permissions,Identity,Recovery,Retention}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum PermissionKind {Read,Write,Execute,Network,Credentials}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum IdentityKind {OsOwner,Provider,Connector,Node}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum RecoveryExample {Backup,Restore,Delete}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ReviewCheck {Scope,Evidence,Impact}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum SecurityCommand {
    View(SecurityView),Permission(PermissionKind),Identity(IdentityKind),Back,
    Example(RecoveryExample),Check(ReviewCheck),Review,Reset,
}
fn local(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl PermissionKind {
    const ALL:[Self;5]=[Self::Read,Self::Write,Self::Execute,Self::Network,Self::Credentials];
    fn label(self)->Text{match self{Self::Read=>Text::SecurityRead,Self::Write=>Text::SecurityWrite,Self::Execute=>Text::SecurityExecute,Self::Network=>Text::SecurityNetwork,Self::Credentials=>Text::SecurityCredentials}}
    fn scope(self,l:Locale)->&'static str{match self{
        Self::Read=>local(l,"Authorized project roots and referenced resources","Raíces autorizadas del proyecto y recursos referenciados"),
        Self::Write=>local(l,"Exact target, patch and revision","Destino, parche y revisión exactos"),
        Self::Execute=>local(l,"Executable, arguments, working directory and process tree","Ejecutable, argumentos, directorio y árbol de procesos"),
        Self::Network=>local(l,"Destination, account, tool and external data scope","Destino, cuenta, herramienta y ámbito de datos externos"),
        Self::Credentials=>local(l,"Account identity and narrowly scoped vault reference","Identidad de cuenta y referencia acotada al almacén de secretos")}}
    fn requirement(self,l:Locale)->&'static str{match self{
        Self::Read=>local(l,"Read access does not imply write or execute","Lectura no implica escritura ni ejecución"),
        Self::Write=>local(l,"Review destructive effects explicitly; preserve revision conflict checks","Revisar efectos destructivos explícitamente; conservar comprobaciones de revisión"),
        Self::Execute=>local(l,"OS-enforced isolation and descendant cancellation need evidence","El aislamiento impuesto por el SO y la cancelación de descendientes requieren evidencia"),
        Self::Network=>local(l,"Connector default ask; no external write without specific authorization","Conectores ask por defecto; sin escritura externa sin autorización específica"),
        Self::Credentials=>local(l,"No secrets in settings, logs, backups or agent payloads","Sin secretos en ajustes, logs, backups ni payloads del agente")}}
}
impl IdentityKind {
    const ALL:[Self;4]=[Self::OsOwner,Self::Provider,Self::Connector,Self::Node];
    fn name(self,l:Locale)->&'static str{match self{Self::OsOwner=>local(l,"OS owner / IPC","Propietario SO / IPC"),Self::Provider=>local(l,"Provider account","Cuenta de proveedor"),Self::Connector=>local(l,"Connector account","Cuenta de conector"),Self::Node=>local(l,"Cluster node","Nodo del clúster")}}
    fn requirement(self,l:Locale)->&'static str{match self{
        Self::OsOwner=>local(l,"Per-user isolation, authenticated IPC, verified ownership and ACL","Aislamiento por usuario, IPC autenticado, propietario y ACL verificados"),
        Self::Provider=>local(l,"Account-bound run, official authentication, separate quota and vault","Run ligado a cuenta, autenticación oficial, cuota y almacén separados"),
        Self::Connector=>local(l,"Account-bound scopes, explicit consent and revocation","Scopes ligados a cuenta, consentimiento explícito y revocación"),
        Self::Node=>local(l,"Verified peer identity, pairing and revocation; separate data-plane trust","Identidad de peer verificada, emparejamiento y revocación; confianza separada del plano de datos")}}
}
impl RecoveryExample {
    fn label(self)->Text{match self{Self::Backup=>Text::SecurityBackup,Self::Restore=>Text::SecurityRestore,Self::Delete=>Text::SecurityDelete}}
    fn blockers(self,l:Locale)->[&'static str;4]{match self{
        Self::Backup=>[
            local(l,"Verified private local destination and ACL","Destino local privado y ACL verificados"),
            local(l,"Authenticated encryption and key management","Cifrado autenticado y gestión de claves"),
            local(l,"Consistent SQLite/CAS snapshot and secret exclusion","Snapshot coherente SQLite/CAS y exclusión de secretos"),
            local(l,"Durability, quota and rotation evidence","Evidencia de durabilidad, cuota y rotación")],
        Self::Restore=>[
            local(l,"Authenticated manifest, hashes and decryptability","Manifiesto autenticado, hashes y capacidad de descifrado"),
            local(l,"Compatible schema, migration and clean staging","Esquema compatible, migración y staging limpio"),
            local(l,"Tombstone reconciliation before exposing recovered history","Conciliación de tombstones antes de exponer historial recuperado"),
            local(l,"No overwrite of valid data; validated recovery and rollback","Sin sobrescribir datos válidos; recuperación y rollback validados")],
        Self::Delete=>[
            local(l,"Explicit authenticated owner and exact deletion target","Propietario autenticado explícito y destino exacto de borrado"),
            local(l,"Reference and active lease checks","Comprobación de referencias y leases activos"),
            local(l,"Durable tombstone and backup reconciliation","Tombstone duradero y conciliación con backups"),
            local(l,"Authorized deletion, audit and verified lifecycle","Borrado autorizado, auditoría y ciclo de vida verificado")],
    }}
}
impl ReviewCheck {
    const ALL:[Self;3]=[Self::Scope,Self::Evidence,Self::Impact];
    fn bit(self)->u8{match self{Self::Scope=>1,Self::Evidence=>2,Self::Impact=>4}}
    fn label(self)->Text{match self{Self::Scope=>Text::SecurityCheckScope,Self::Evidence=>Text::SecurityCheckEvidence,Self::Impact=>Text::SecurityCheckImpact}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum Detail {Permission(PermissionKind),Identity(IdentityKind)}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Review {example:RecoveryExample,checks:u8,reviewed:bool}
impl Review {
    fn new(example:RecoveryExample)->Self{Self{example,checks:0,reviewed:false}}
    fn complete(self)->bool{self.checks==7}
}
#[derive(Default)]
pub(crate) struct SecurityState {pub revision:u64,view:SecurityView,detail:Option<Detail>,example:Option<RecoveryExample>,review:Option<Review>}
type Control=(&'static str,Text,SecurityCommand,bool);
type Line=(String,Option<SecurityCommand>);
impl SecurityState {
    pub fn enter(&mut self){self.revision=self.revision.saturating_add(1);self.dismiss_review();}
    pub fn dismiss_review(&mut self){self.review=None;}
    #[cfg(test)]
    pub fn has_example(&self)->bool{self.example.is_some()}
    #[cfg(test)]
    pub fn reviewed(&self)->bool{self.review.is_some_and(|r|r.reviewed)}
    fn current_review(&self)->Option<Review>{self.review.filter(|r|Some(r.example)==self.example)}
    pub fn allowed(&self,c:SecurityCommand)->bool {
        if self.revision==u64::MAX{return false;}
        match c{
            SecurityCommand::View(v)=>v!=self.view||self.detail.is_some(),
            SecurityCommand::Permission(_)=>self.view==SecurityView::Permissions&&self.detail.is_none(),
            SecurityCommand::Identity(_)=>self.view==SecurityView::Identity&&self.detail.is_none(),
            SecurityCommand::Back=>self.detail.is_some(),
            SecurityCommand::Example(e)=>self.view==SecurityView::Recovery&&self.example!=Some(e),
            SecurityCommand::Check(_)=>self.view==SecurityView::Recovery&&self.example.is_some()&&!self.current_review().is_some_and(|r|r.reviewed),
            SecurityCommand::Review=>self.view==SecurityView::Recovery&&self.current_review().is_some_and(|r|r.complete()&&!r.reviewed),
            SecurityCommand::Reset=>self.view==SecurityView::Recovery&&self.current_review().is_some(),
        }
    }
    pub fn apply(&mut self,c:SecurityCommand)->bool{
        if !self.allowed(c){return false;}
        match c{
            SecurityCommand::View(v)=>{self.view=v;self.detail=None;self.dismiss_review();}
            SecurityCommand::Permission(p)=>self.detail=Some(Detail::Permission(p)),
            SecurityCommand::Identity(i)=>self.detail=Some(Detail::Identity(i)),
            SecurityCommand::Back=>self.detail=None,
            SecurityCommand::Example(e)=>{self.example=Some(e);self.dismiss_review();}
            SecurityCommand::Check(check)=>{
                let Some(e)=self.example else{return false;};
                let mut r=self.current_review().unwrap_or_else(||Review::new(e));
                r.checks^=check.bit();self.review=Some(r);
            }
            SecurityCommand::Review=>{let Some(r)=self.review.as_mut() else{return false;};r.reviewed=true;}
            SecurityCommand::Reset=>self.dismiss_review(),
        }
        self.revision+=1;true
    }
    pub fn controls(&self)->Vec<Control>{
        let mut out=vec![
            ("security-permissions",Text::SecurityPermissions,SecurityCommand::View(SecurityView::Permissions),self.view==SecurityView::Permissions),
            ("security-identity",Text::SecurityIdentity,SecurityCommand::View(SecurityView::Identity),self.view==SecurityView::Identity),
            ("security-recovery",Text::SecurityRecovery,SecurityCommand::View(SecurityView::Recovery),self.view==SecurityView::Recovery),
            ("security-retention",Text::SecurityRetention,SecurityCommand::View(SecurityView::Retention),self.view==SecurityView::Retention)];
        if self.detail.is_some(){out.push(("security-back",Text::SettingsBack,SecurityCommand::Back,false));return out;}
        if self.view==SecurityView::Recovery{
            for (id,e) in [("security-backup",RecoveryExample::Backup),("security-restore",RecoveryExample::Restore),("security-delete",RecoveryExample::Delete)]{out.push((id,e.label(),SecurityCommand::Example(e),self.example==Some(e)));}
            if self.example.is_some(){
                for (id,c) in [("security-scope",ReviewCheck::Scope),("security-evidence",ReviewCheck::Evidence),("security-impact",ReviewCheck::Impact)]{
                    out.push((id,c.label(),SecurityCommand::Check(c),self.current_review().is_some_and(|r|r.checks&c.bit()!=0)));
                }
                out.push(("security-review",Text::SecurityReview,SecurityCommand::Review,self.current_review().is_some_and(|r|r.reviewed)));
                out.push(("security-reset",Text::SecurityReset,SecurityCommand::Reset,false));
            }
        }
        out
    }
    pub fn lines(&self,l:Locale)->Vec<Line>{
        let unknown=local(l,"Unknown / not verified","Desconocido / no verificado");
        let blocked=local(l,"Unavailable in this offline fixture; no authority","No disponible en este ejemplo offline; sin autoridad");
        let mut rows=vec![(local(l,"Policy reference and examples only; no authority, credentials or sensitive operations.","Referencia de políticas y ejemplos; sin autoridad, credenciales ni operaciones sensibles.").into(),None)];
        if let Some(detail)=self.detail{
            match detail{
                Detail::Permission(p)=>{
                    rows.push((l.text(p.label()).into(),None));rows.push((p.scope(l).into(),None));rows.push((p.requirement(l).into(),None));
                    rows.push((format!("{}: {unknown}",local(l,"Effective grant / owner / scope / expiry","Permiso efectivo / propietario / ámbito / caducidad")),None));
                    rows.push((blocked.into(),None));
                }
                Detail::Identity(i)=>{
                    rows.push((i.name(l).into(),None));rows.push((i.requirement(l).into(),None));
                    rows.push((format!("{}: {unknown}",local(l,"Identity / authentication / expiry / revocation","Identidad / autenticación / caducidad / revocación")),None));
                    rows.push((blocked.into(),None));
                }
            }
            return rows;
        }
        match self.view{
            SecurityView::Permissions=>{
                rows.push((local(l,"F05 / A3: separate permissions by scope and tool; connector default ask. No grant inferred from a selected row.","F05 / A3: permisos separados por ámbito y herramienta; conectores ask por defecto. Ningún permiso se deduce de seleccionar una fila.").into(),None));
                for p in PermissionKind::ALL{rows.push((format!("{} · {unknown}",l.text(p.label())),Some(SecurityCommand::Permission(p))));}
            }
            SecurityView::Identity=>{
                for i in IdentityKind::ALL{rows.push((format!("{} · {unknown}",i.name(l)),Some(SecurityCommand::Identity(i))));}
                rows.push((local(l,"A2: subscription usage separate from API spend; additional monthly API budget 0 EUR.","A2: consumo de suscripción separado del gasto API; presupuesto API mensual adicional 0 EUR.").into(),None));
            }
            SecurityView::Recovery=>{
                if let Some(e)=self.example{
                    rows.push((l.text(e.label()).into(),None));
                    for blocker in e.blockers(l){rows.push((format!("{}: {blocker}",local(l,"Required evidence not verified","Evidencia necesaria no verificada")),None));}
                    rows.push((local(l,"Review acknowledges these missing requirements. It cannot certify them or remove blockers.","La revisión reconoce los requisitos ausentes. No puede certificarlos ni eliminar bloqueos.").into(),None));
                    let count=self.current_review().map_or(0,|r|r.checks.count_ones());
                    rows.push((format!("{}: {count}/3",local(l,"Acknowledged review items","Elementos de revisión reconocidos")),None));
                    for check in ReviewCheck::ALL{
                        let checked=self.current_review().is_some_and(|r|r.checks&check.bit()!=0);
                        rows.push((format!("{} · {}",l.text(check.label()),if checked{local(l,"Acknowledged","Reconocido")}else{local(l,"Not reviewed","Sin revisar")}),None));
                    }
                    if self.current_review().is_some_and(|r|r.reviewed){rows.push((local(l,"Example reviewed locally; all execution blockers remain.","Ejemplo revisado localmente; todos los bloqueos de ejecución permanecen.").into(),None));}
                    rows.push((blocked.into(),None));
                }else{rows.push((local(l,"Choose an example to inspect requirements, not to perform an operation.","Elige un ejemplo para inspeccionar requisitos, no para realizar una operación.").into(),None));}
            }
            SecurityView::Retention=>{
                for (title,value) in [
                    (local(l,"History and decisions","Historial y decisiones"),local(l,"Until manual deletion","Hasta borrado manual")),
                    (local(l,"Backups","Copias de seguridad"),local(l,"Automatic, local, encrypted; exclude secrets","Automáticas, locales, cifradas; excluir secretos")),
                    (local(l,"Initial technical rotation","Rotación técnica inicial"),local(l,"7 daily + 4 weekly","7 diarias + 4 semanales")),
                    (local(l,"Operational logs","Logs operativos"),local(l,"30 days (technical default)","30 días (default técnico)")),
                    (local(l,"Detailed telemetry","Telemetría detallada"),local(l,"7 days (technical default)","7 días (default técnico)")),
                    (local(l,"Destination","Destino"),local(l,"Private local path; no NAS/cloud by default","Ruta local privada; sin NAS/cloud por defecto")),
                    (local(l,"Deletion and recovery","Borrado y recuperación"),local(l,"References, tombstones and backup reconciliation","Referencias, tombstones y conciliación de backups")),
                ]{rows.push((format!("{title}: {value}"),None));}
                rows.push((local(l,"A4 / D17 approved policy and technical defaults, not applied settings or observed storage.","A4 / D17: política aprobada y defaults técnicos, no ajustes aplicados ni almacenamiento observado.").into(),None));
                rows.push((format!("{}: {unknown}",local(l,"Actual retention, encrypted backups and next rotation","Retención efectiva, backups cifrados y próxima rotación")),None));
            }
        }
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn recovery(e:RecoveryExample)->SecurityState{let mut s=SecurityState::default();assert!(s.apply(SecurityCommand::View(SecurityView::Recovery)));assert!(s.apply(SecurityCommand::Example(e)));s}
    #[test]
    fn permission_identity_and_recovery_actions_are_scoped(){
        let mut s=SecurityState::default();assert!(!s.apply(SecurityCommand::Identity(IdentityKind::Node)));assert!(!s.apply(SecurityCommand::Example(RecoveryExample::Backup)));
        assert!(s.apply(SecurityCommand::Permission(PermissionKind::Credentials)));assert!(!s.apply(SecurityCommand::Permission(PermissionKind::Read)));
        assert!(s.apply(SecurityCommand::View(SecurityView::Identity)));assert!(s.apply(SecurityCommand::Identity(IdentityKind::Node)));assert!(!s.apply(SecurityCommand::Check(ReviewCheck::Scope)));
    }
    #[test]
    fn review_requires_every_distinct_check_and_can_be_unchecked(){
        let mut s=recovery(RecoveryExample::Restore);assert!(!s.apply(SecurityCommand::Review));
        for c in ReviewCheck::ALL{assert!(s.apply(SecurityCommand::Check(c)));}
        assert!(s.apply(SecurityCommand::Check(ReviewCheck::Scope)));assert!(!s.apply(SecurityCommand::Review));
        assert!(s.apply(SecurityCommand::Check(ReviewCheck::Scope)));assert!(s.apply(SecurityCommand::Review));assert!(!s.apply(SecurityCommand::Review));assert!(!s.apply(SecurityCommand::Check(ReviewCheck::Scope)));
    }
    #[test]
    fn reviewed_example_keeps_all_blockers_and_no_authority(){
        let mut s=recovery(RecoveryExample::Backup);let before=s.lines(Locale::En);
        for c in ReviewCheck::ALL{assert!(s.apply(SecurityCommand::Check(c)));}
        assert!(s.apply(SecurityCommand::Review));let after=s.lines(Locale::En);
        let blockers=|rows:&Vec<Line>|rows.iter().filter(|(t,_)|t.starts_with("Required evidence")).map(|(t,_)|t.clone()).collect::<Vec<_>>();
        assert_eq!(blockers(&before),blockers(&after));assert_eq!(blockers(&after).len(),4);assert!(after.iter().any(|(t,_)|t.contains("no authority")));
    }
    #[test]
    fn review_is_invalidated_by_example_change_reset_and_navigation(){
        let mut s=recovery(RecoveryExample::Backup);assert!(s.apply(SecurityCommand::Check(ReviewCheck::Scope)));
        assert!(s.apply(SecurityCommand::Example(RecoveryExample::Delete)));assert!(s.current_review().is_none());
        assert!(s.apply(SecurityCommand::Check(ReviewCheck::Evidence)));assert!(s.apply(SecurityCommand::Reset));assert!(s.current_review().is_none());
        assert!(s.apply(SecurityCommand::Check(ReviewCheck::Impact)));assert!(s.apply(SecurityCommand::View(SecurityView::Retention)));assert!(s.current_review().is_none());
    }
    #[test]
    fn retention_is_reference_only_and_exact(){
        let mut s=SecurityState::default();assert!(s.apply(SecurityCommand::View(SecurityView::Retention)));
        let rows=s.lines(Locale::En);
        for expected in ["Until manual deletion","7 daily + 4 weekly","30 days","7 days","not applied settings"]{assert!(rows.iter().any(|(t,_)|t.contains(expected)));}
        assert!(!s.apply(SecurityCommand::Example(RecoveryExample::Delete)));assert!(!s.apply(SecurityCommand::Review));
    }
    #[test]
    fn restore_mentions_tombstone_reconciliation(){
        let s=recovery(RecoveryExample::Restore);
        assert!(s.lines(Locale::En).iter().any(|(t,_)|t.contains("Tombstone reconciliation")));
        assert!(s.lines(Locale::Es).iter().any(|(t,_)|t.contains("tombstones")));
    }
    #[test]
    fn refresh_clears_review_without_changing_example(){
        let mut s=recovery(RecoveryExample::Delete);for c in ReviewCheck::ALL{assert!(s.apply(SecurityCommand::Check(c)));}assert!(s.apply(SecurityCommand::Review));s.enter();assert!(!s.reviewed());assert_eq!(s.example,Some(RecoveryExample::Delete));assert!(!s.apply(SecurityCommand::Review));
    }
    #[test]
    fn exhausted_revision_fails_closed(){
        let mut s=recovery(RecoveryExample::Restore);s.revision=u64::MAX;assert!(!s.apply(SecurityCommand::Check(ReviewCheck::Scope)));s.enter();assert_eq!(s.revision,u64::MAX);
    }
}
