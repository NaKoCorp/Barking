---
title: Dépannage
description: Les messages d'erreur de barking-node et barking-push, leurs causes et la façon d'y remédier.
---

Quand ils ne peuvent pas démarrer ou qu'une commande échoue, `barking-node` et `barking-push` affichent une ligne qui commence par `error:` et sortent avec le code 1. Les messages ne reprennent jamais une adresse de la configuration. Les messages restent en anglais, tels que les programmes les affichent ; cette page les classe par symptôme.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Un relais voit l'adresse IP des clients qui s'y connectent. Voir [Sécurité](../security/index.md).

## Le nœud ne démarre pas

| Message | Cause et solution |
|---|---|
| `` error: invalid configuration: <dir> is not initialized (`barking-node init`) `` | Pas de `node.key` dans le répertoire de données. Lancez `barking-node init` avec le même `--config` ou `--data-dir`, sous l'utilisateur du service. |
| `error: invalid configuration: <dir>/node.key must have mode 0600 (readable by other users)` | Le groupe ou les autres peuvent lire la clé. Passez-la en `chmod 600`. |
| `error: invalid configuration: <dir>/node.key must be a regular file (neither a symbolic link nor another type)` | La clé est un lien symbolique ou n'est pas un fichier. Placez le fichier lui-même dans le répertoire de données. |
| `error: invalid configuration: node key unreadable`, `node key has the wrong size` | `node.key` est abîmé ou n'est pas une clé de nœud. Restaurez-le depuis votre sauvegarde. |
| `error: invalid configuration: cannot read <file>: No such file or directory (os error 2)` | Le chemin passé à `--config` est faux. |
| `` error: invalid configuration: cannot listen on a `listen` address: Address already in use (os error 98) `` | Un autre programme, ou un autre nœud, occupe ce port UDP. Le texte après les deux-points vient du système et change avec lui. |
| `error: incompatible database (schema_version <n>)` | `status` ou `peers` sur une base du schéma précédent (6, releases 0.13) : démarrez le nœud une fois, `run` la migre. Tout autre numéro (5 pour la release 0.12) : la base vient d'une release que celle-ci ne sait pas migrer ; gardez `node.key`, mettez `node.db` de côté et laissez le nœud en créer une nouvelle. |
| `error: invalid configuration: <dir> is already initialized` | `init` sur un répertoire de données qui contient déjà `node.key` ou `node.db`. Rien n'a été modifié. |

Quand le groupe ou les autres peuvent lire le répertoire de données, le nœud démarre quand même mais affiche `` warning: directory <dir> is accessible to the group or others (mode <mode>); `chmod 700` is recommended. ``

## Erreurs de configuration

Une valeur erronée arrête le nœud avec `error: invalid configuration:` suivi du problème. Quand le problème se trouve dans le TOML lui-même, ou dans une valeur de `[dht]` ou de `[info]`, le message cite la ligne :

```text
error: invalid configuration: TOML parse error at line 3, column 1
  |
3 | [dht]
  | ^^^^^
dht.public_addr: non-routable address (allow_private_addrs = false)
```

| Message | Cause et solution |
|---|---|
| `` unknown field `<key>`, expected one of … `` | Une clé mal orthographiée, ou placée dans la mauvaise table. Le message liste les clés valables. |
| `pow_bits = <n> outside 1..=24` | `pow_bits` doit être compris entre 1 et 24. |
| `listen: at least one address`, `listen: invalid address "<value>" (expected ip:port)` | `listen` est vide, ou contient un nom ou une valeur sans port. |
| `max_connections and max_connections_per_*: at least 1`, `storage_max_bytes: at least 1`, `max_db_jobs, min_send_rate and log_interval_secs: at least 1`, `max_db_jobs_per_prefix: at least 1` | Une limite réglée à 0. |
| `max_response_bytes_per_ip: at least 1 MiB (one page)`, `max_response_bytes_in_flight: at least 1 MiB` | Un plafond de réponse inférieur à une page. |
| `dht.public_addr: invalid address (expected ip:port)` | Un nom DNS, ou pas de port. La fiche exige une adresse IP. |
| `dht.public_addr: non-routable address (allow_private_addrs = false)` | Une adresse privée, de bouclage ou réservée. Indiquez l'adresse publique, ou réglez `allow_private_addrs = true` pour un essai. |
| `dht.public_addr: at most one address per family` | Deux adresses IPv4 ou deux adresses IPv6. |
| `dht.public_addr: IPv4 written as IPv6, publish it as IPv4` | Une adresse comme `[::ffff:203.0.113.7]`. Écrivez `203.0.113.7`. |
| `dht.public_addr: IPv4 published without an IPv4 or [::] listen address` | Ajoutez une adresse IPv4 ou `[::]` à `listen`. |
| `dht.public_addr: IPv6 published without an IPv6 listen address` | Ajoutez une adresse IPv6, comme `[::]:4433`, à `listen`. |
| `dht.replication_bytes_per_hour: at least 1` | Le plafond de recopie vaut 0. |
| `dht.bootstrap: bootstrap entry without '@' (expected: identifier@ip:port)`, `invalid node identifier in the bootstrap entry`, `invalid address in the bootstrap entry (expected: ip:port)` | Une entrée `bootstrap` mal formée. |
| `info.probe_relays: entry <i> invalid (expected identifier@host:port)` | L'entrée numéro `<i>`, comptée à partir de 0, est mal formée. |
| `info.probe_relays: entry <i> listed twice`, `at most 32 entries`, `at most 4 hosts per relay identifier` | Entrées en double ou trop nombreuses. |
| `info.probe_relays: entry <i> has an invalid or non-routable host (dht.allow_private_addrs = false)` | Une adresse IP privée, ou un hôte qui n'est pas un nom valable. |

## Le nœud tourne mais personne ne le joint

- **`[dht] without public_addr: table disabled, plain relay` dans le journal.** Le nœud est hors de la table de hachage, et les compilations release des clients ne s'en serviront pas. Renseignez `[dht] public_addr` : voir [Réseau](network.md#rejoindre-la-table-de-hachage).
- **`table: 0 peers reached at startup`.** Le nœud n'a joint aucun autre nœud : ni ses pairs enregistrés, ni la liste intégrée, ni ses entrées `bootstrap`. Vérifiez que l'UDP sortant est autorisé. Avec `allow_private_addrs`, la liste intégrée est ignorée : ajoutez une entrée `bootstrap`.
- **Les clients n'arrivent pas à se connecter.** Vérifiez que l'UDP (pas le TCP) atteint le port depuis l'extérieur : redirection du routeur, pare-feu de la machine, interface de l'hébergeur, et règles IPv6 aussi. Voir [Ports et pare-feu](network.md#ports-et-pare-feu).
- **`barking node add` échoue avec `could not prove its identity at this address`.** L'adresse ou l'identifiant donnés au client ne correspondent pas à ce nœud, ou le port est fermé.
- **Beaucoup de refus `RateLimited` ou `NodeFull` dans la ligne de journal.** Une limite est atteinte. Voir [Ressources](operate.md#ressources).

## Recherche d'origine

| Ligne de journal | Cause |
|---|---|
| `origin: lookup failed, retrying in <n> min` | Team Cymru n'a pas répondu, ou le résolveur a échoué, 3 fois de suite, et la base d'adresses IP intégrée au nœud ne connaît pas l'opérateur de l'adresse. Le nœud réessaie après 1, 5 puis 15 minutes, puis toutes les heures, et garde la dernière origine connue. Une ligne juste après le démarrage est courante : un résolveur échoue souvent à la première requête d'un nom. |
| `origin: Team Cymru did not answer in full, origin from the IP base or without a name, retrying in <n> min` | La première requête à Cymru a échoué et l'origine vient de la base d'adresses IP intégrée au nœud, ou le nom de l'opérateur manque. Le bilan porte le numéro de l'opérateur et le pays, sans nom. Le nœud réessaie selon le même calendrier et complète le nom dès que Cymru répond. |
| `origin: system DNS configuration unreadable, no lookup` | Le nœud n'a pas pu lire la configuration du résolveur du système (`/etc/resolv.conf`). Dans un conteneur sur une base vide, vérifiez que Docker en fournit une. |

Pour arrêter la recherche, réglez `[info] origin_lookup = false`.

## Réveils

- **`wake-ups: … failed` augmente dans la ligne de journal du nœud.** Le nœud n'arrive pas à joindre le relais de push désigné par les abonnements. Si le nœud et le relais sont derrière le même routeur, voir [le NAT en épingle](compose.md#vérifier-que-le-nœud-joint-son-relais).
- **`wake-ups: … dropped`.** La file de réveils du nœud était pleine ; elle contient 10 000 réveils.

## Relais de push

| Message | Cause et solution |
|---|---|
| `error: configuration: <file>: No such file or directory (os error 2)` | Le chemin passé à `--config` est faux. |
| `error: configuration: seal_keys must hold 1 or 2 keys` | Listez une clé de scellement, ou deux pendant un changement de clé. |
| `error: configuration: duplicate seal key id` | Deux clés de scellement ont le même identifiant. |
| `error: configuration: apns_environments is empty`, `error: configuration: duplicate apns_environments entry` | Listez `"Production"`, `"Sandbox"` ou les deux, chacun une fois, ou retirez la clé pour garder la valeur par défaut. |
| `error: configuration: listen is empty`, `error: configuration: connection limits must be positive`, `error: configuration: log_interval_secs must be positive` | Une valeur obligatoire est vide ou vaut 0. |
| `error: <file>: No such file or directory (os error 2)` | Un fichier de clé cité dans la configuration manque. |
| `error: <file> must have mode 0600 (readable by other users)` | Passez le fichier de clé en `chmod 600`, au nom de l'utilisateur du service. |
| `error: APNs key unreadable` | `key_file` n'est pas un fichier `.p8` PEM PKCS#8. Téléchargez à nouveau la clé chez Apple. |
| `error: seal key v2 refused: generate a new v3 key` | La clé de scellement est une clé X25519 brute de 32 octets d'une version précédente. Créez-en une nouvelle avec `seal-keygen`, sous un identifiant autre que 1 ou 2, publiez un build de l'app avec sa clé publique, puis détruisez l'ancien fichier. |
| `error: node key unreadable`, `error: <file>: seal key must be BKPS3 followed by 32 bytes` | Un fichier de clé est abîmé ou n'est pas du bon type. Recréez-le avec `keygen-node` ou `seal-keygen`. |
| `error: configuration: the host trust store has no root certificates, APNs TLS cannot be verified (install ca-certificates, or set SSL_CERT_FILE / SSL_CERT_DIR)` | Installez les certificats racines du système, ou pointez ces variables vers un fichier de certificats. L'image en contient déjà. |
| `error: configuration: APNs URLs must use https` | `production_url` ou `sandbox_url` commence par `http://`. |
| `error: invalid listen address` | Une entrée de `listen` n'a pas la forme `ip:port`. |
| `error: <file> already exists`, `error: File exists (os error 17)` | `keygen-node` ou `seal-keygen` refuse d'écraser une clé. Choisissez un autre `--out`. |

Pendant le fonctionnement :

- **`relay unavailable: APNs failing`.** Les envois du relais vers Apple échouent de son fait : identifiants refusés (un `.p8` révoqué, un `key_id` ou un `team_id` faux), pas de route vers Apple, ou serveurs d'Apple en panne. Les lignes `apns errors code=<n>` précisent lequel. Le relais refuse les connexions jusqu'à écrire `relay available again`.
- **`invalid` augmente.** Des jetons scellés avec une clé que le relais n'a plus (un build de l'app qui utilise encore une clé de scellement retirée), ou pour un environnement APNs absent de `apns_environments` (un build de développement sur un relais de production).
- **`unregistered` augmente.** Apple indique que les jetons d'appareil ne sont plus valables, par exemple après la suppression de l'app.
- **`drain timed out: in-flight pushes abandoned`.** À l'arrêt, des envois ne se sont pas terminés en 10 secondes.

## Pour la suite

- [Exploiter](operate.md), pour le format des journaux.
- [Signaler une faille](../security/report.md), si ce que vous avez trouvé est un problème de sécurité.
