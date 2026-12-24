---
title: Configuration
description: Chaque clé de barking-node.toml, avec sa valeur par défaut, une valeur pour petit appareil et son effet.
---

`barking-node run --config <fichier>` lit un fichier TOML. Toute clé absente prend sa valeur par défaut ; une clé inconnue, ou une valeur hors limites, arrête le nœud au démarrage avec une erreur qui nomme la clé. Sans `--config`, le nœud tourne avec toutes les valeurs par défaut.

L'exemple commenté est [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml). Ses valeurs sont celles par défaut, sauf mention contraire ; les lignes qui commencent par `#` ne sont pas lues.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Un relais voit l'adresse IP des clients qui s'y connectent. Voir [Sécurité](../security/index.md).

Les valeurs « petit appareil » viennent du fichier d'exemple et visent un Raspberry Pi doté de 1 Gio de mémoire et d'une carte SD. Une clé sans valeur de ce type garde aussi sa valeur par défaut sur ces machines.

## Premier niveau

Ces clés se placent avant toute `[table]` dans le fichier.

### `listen`

Adresses UDP sur lesquelles le nœud écoute, pour QUIC, sous la forme `ip:port`. Par défaut : `["[::]:4433"]`.

Sous Linux, `[::]` accepte aussi l'IPv4 quand `net.ipv6.bindv6only=0`, le réglage habituel. Sinon, listez les deux familles : `listen = ["0.0.0.0:4433", "[::]:4433"]`. Chaque famille publiée dans `[dht] public_addr` doit avoir une adresse d'écoute qui la sert. Il faut au moins une adresse.

### `data_dir`

Répertoire de `node.key` (mode `0600`) et de `node.db`, créés par `barking-node init`, et de `chunks/`, les morceaux de pièces jointes, créé au démarrage. Par défaut : `/var/lib/barking-node`.

`run` et `init --config` le lisent ici. `status` et `peers` ne lisent pas la configuration : passez-leur `--data-dir` si vous l'avez changé.

### `storage_max_bytes`

Plafond des octets stockés, paquets et accusés de réception confondus. Par défaut : `1073741824` (1 Gio). Petit appareil : `268435456` (256 Mio).

Une fois plein, le nœud refuse les nouveaux paquets avec `NodeFull`. À mesure qu'il se remplit, la preuve de travail qu'il demande aux clients augmente aussi. Au moins 1.

### `attachments_max_bytes`

Plafond des octets de morceaux de pièces jointes gardés, à part de `storage_max_bytes`. Par défaut : `21474836480` (20 Gio). Petit appareil : `0`, ou quelques Gio sur un disque plutôt qu'une carte SD.

Les morceaux sont des fragments chiffrés de 4 Mio au plus des fichiers que les gens envoient ; le nœud garde chacun 7 jours au plus, dans des fichiers sous `chunks/` dans `data_dir`. Une fois le plafond atteint, les nouveaux morceaux sont refusés avec `NodeFull`, et la preuve de travail demandée pour un morceau augmente à mesure qu'il se remplit. `0` désactive les pièces jointes : le nœud refuse les morceaux avec `Unsupported` et son enregistrement ne les annonce pas, les clients ne le choisissent donc pas.

### `attachments_bytes_per_ip_per_day`

Octets de morceaux de pièces jointes qu'une adresse IPv4, ou un préfixe IPv6 /64, peut déposer par jour. Par défaut : `2147483648` (2 Gio). Au moins un morceau, `4194320`. Un /24 IPv4 et un /56 IPv6 peuvent déposer quatre fois cela, un /48 IPv6 huit fois.

Au-delà, les morceaux de cette adresse sont refusés avec `RateLimited` jusqu'à ce que l'allocation se reconstitue au fil de la journée. Seuls comptent les morceaux que le nœud finit par garder : un transfert coupé ou refusé rend ses octets. Chaque adresse peut aussi avoir 4 transferts de morceaux à la fois et faire passer 8 Mio/s de morceaux ; le nœud, 64 transferts à la fois en tout, dont 48 au plus pour les envois et 48 au plus pour les téléchargements. Un transfert qui tombe sous 32 Kio/s, après 15 secondes de marge, est coupé.

### `attachments_held_percent_per_ip`, `attachments_held_percent_per_prefix`, `attachments_held_percent_per_ipv6_48`

Part de `attachments_max_bytes`, en pourcentage de 1 à 100, que les morceaux déposés depuis une adresse IPv4 ou un préfixe IPv6 /64, depuis un /24 IPv4 ou un /56 IPv6, et depuis un /48 IPv6 peuvent occuper à la fois. Par défaut : `5`, `10` et `20` (avec le plafond par défaut, 1 Gio, 2 Gio et 4 Gio). Jamais moins d'un morceau.

Au-delà, les morceaux de ce groupe sont refusés avec `NodeFull`, et le client les place sur un autre nœud ; la part se libère à mesure que ses morceaux expirent ou sont supprimés. Le nœud note le groupe de chaque morceau qu'il garde sous la forme d'un hachage à clé du groupe, jamais l'adresse.

### `pow_bits`

Difficulté de base de la preuve de travail qu'un client joint à chaque paquet, en bits, de 1 à 24. Par défaut : `18`.

Le nœud y ajoute un supplément selon la taille du paquet, le nombre de paquets déjà présents dans la boîte aux lettres et le remplissage du nœud. Les copies venant d'autres nœuds responsables n'ont besoin que de la base plus le supplément de taille. Une valeur plus haute coûte plus de temps de calcul aux clients à chaque dépôt.

### `max_connections`

Connexions simultanées, tous pairs confondus. Par défaut : `1000`. Petit appareil : `200`.

Quand la table est pleine, la connexion inactive depuis le plus longtemps du /48 (IPv6) ou du /24 (IPv4) le plus représenté cède sa place.

### `max_connections_per_ip`

Connexions simultanées par adresse IPv4, ou par préfixe /64 en IPv6. Par défaut : `8`.

Derrière Docker Desktop sur un Mac, tous les pairs peuvent sembler venir de la même adresse : cette limite s'applique alors à eux tous ensemble. Voir [Docker Compose](compose.md#héberger-sur-un-mac).

### `max_connections_per_ipv6_56`

Connexions simultanées par préfixe IPv6 /56. Par défaut : `32`.

### `max_connections_per_ipv6_48`

Connexions simultanées par préfixe IPv6 /48. Par défaut : `64`.

### `max_connections_per_ipv4_24`

Connexions simultanées par bloc IPv4 /24. Par défaut : `32`.

### `max_response_bytes_in_flight`

Octets de réponses en cours d'envoi, tous pairs confondus. Par défaut : `67108864` (64 Mio). Petit appareil : `16777216` (16 Mio).

La mémoire réellement utilisée vaut environ le double. Au moins 1 Mio.

### `max_response_bytes_per_ip`

Octets de réponses en cours d'envoi vers une même adresse (un /64 en IPv6). Par défaut : `4194304` (4 Mio). Petit appareil : `2097152` (2 Mio).

Au moins 1 Mio, soit une page de relève.

### `max_db_jobs`

Opérations sur la base en cours ou en attente, tous pairs confondus. Par défaut : `64`. Petit appareil : `16`.

Au-delà, les requêtes sont refusées avec `RateLimited`. Une adresse IPv4 ou un /64 IPv6 dispose au plus d'un seizième de cette file.

### `max_db_jobs_per_prefix`

Part de la file d'opérations pour un /48 IPv6 ou un /24 IPv4. Par défaut : `max_db_jobs / 8` (soit `8` avec la file par défaut). Au moins 1 si elle est indiquée.

### `min_send_rate`

Débit minimal attendu d'un lecteur, en octets par seconde. Par défaut : `32768` (32 Kio/s).

Il fixe combien de temps le nœud attend un lecteur lent : le délai d'écriture d'une réponse s'allonge de sa taille divisée par ce débit, jusqu'à 60 secondes.

### `log_interval_secs`

Période de la ligne de journal agrégée, en secondes. Par défaut : `60`. Voir [Exploiter](operate.md#journaux).

## [dht]

La table de hachage entre nœuds (S/Kademlia). Sans cette table dans le fichier, ou sans `public_addr` dedans, la table est désactivée : le nœud reste un simple relais et répond `Unsupported` aux requêtes de la table. Quand `[dht]` est présente sans `public_addr`, il écrit aussi `[dht] without public_addr: table disabled, plain relay` au démarrage. Les compilations release du client n'utilisent que des nœuds qui participent à la table. Voir [Réseau](network.md).

### `public_addr`

Une ou deux adresses publiques du nœud, sous la forme `ip:port` avec le port d'écoute : au plus une IPv4 et une IPv6. Par défaut : aucune (table désactivée).

Elles sont publiées dans la fiche signée du nœud : ce doivent être des adresses IP, pas des noms DNS. Une adresse privée ou non routable est refusée, sauf avec `allow_private_addrs = true` ; une adresse IPv4 écrite en IPv6 est refusée elle aussi.

```toml
[dht]
public_addr = ["203.0.113.7:4433", "[2001:db8::7]:4433"]
```

### `bootstrap`

Nœuds supplémentaires à contacter au démarrage, sous la forme `identifiant@ip:port`. Par défaut : aucun.

Le nœud les essaie quand moins de 3 des pairs qu'il a enregistrés répondent, après la liste intégrée au binaire (les relais publics du mainteneur). Un nœud avec `allow_private_addrs` ignore la liste intégrée et a besoin d'au moins une entrée ici.

### `allow_private_addrs`

Accepte les adresses non routables : dans `public_addr`, dans les fiches des pairs, et pour les relais de push des réveils et de `probe_relays`. Par défaut : `false`.

Réservé aux essais et aux réseaux locaux fermés. Les compilations release des clients refusent ces nœuds de toute façon. Un tel nœud ne contacte jamais la liste intégrée : seulement les entrées `bootstrap`.

### `replication_bytes_per_hour`

Plafond de ce que le nœud envoie par heure quand il recopie des paquets vers les autres nœuds responsables des mêmes boîtes aux lettres. Par défaut : `536870912` (512 Mio). Petit appareil : `134217728` (128 Mio).

Une fois le plafond atteint, la passe de copie s'arrête et reprend à la suivante. Un même nœud en reçoit au plus un cinquième. Au moins 1.

## [wake]

Les réveils des iPhone. Le nœud garde des abonnements aux réveils, au plus 4 par boîte aux lettres, et quand un message arrive dans une boîte abonnée, il transmet le jeton scellé au relais de push désigné par l'abonnement, au plus une fois par minute et par abonnement. Les jetons sont scellés pour le relais de push : le nœud n'apprend rien de l'appareil. Voir [Relais de push](push.md).

### `enabled`

Accepte les abonnements et envoie les réveils. Par défaut : `true`.

Avec `false`, le nœud refuse les abonnements, n'envoie aucun réveil, ne fait aucune vérification de `probe_relays` et n'indique aucun lien de push dans `Info`.

### `max_subscriptions`

Plafond des abonnements stockés, toutes boîtes confondues. Par défaut : `1000000`. Petit appareil : `100000`. Chaque abonnement stocke un jeton scellé de 1 344 octets au plus (scellement hybride X25519 et ML-KEM-768) : environ 1,3 Go de base au plafond par défaut, environ 130 Mo à `100000`.

Une fois ce plafond atteint, un nouvel abonnement est refusé avec `NodeFull` tant que sa boîte aux lettres a encore des places libres. Seule une boîte pleine récupère une place : un abonnement qui prouve la propriété de la boîte (possible pour une boîte d'introduction) y évince le plus ancien abonnement sans preuve, sinon le plus ancien avec preuve, si bien que le total n'augmente pas.

## [info]

Le bilan public du nœud, la requête `Info`. N'importe qui peut l'envoyer ; l'app affiche la réponse dans sa liste de nœuds. Un bilan contient la version du logiciel, le protocole et la durée de fonctionnement ; le remplissage du nœud, par grands paliers (faible, moyen, élevé, plein) pour le stockage et pour les abonnements, jamais en chiffres exacts ; l'état du lien vers un relais de push nommé par le demandeur ; et l'origine du nœud, quand elle est connue. Le bilan est calculé à l'avance : y répondre ne lit pas la base, et le nœud n'écrit rien sur celui qui demande.

### `origin_lookup`

Recherche l'origine du nœud : le système autonome et le pays de sa propre adresse publique. Par défaut : `true`.

La recherche a lieu au démarrage, puis 24 heures après une recherche complète. Chaque requête est tentée 3 fois, à 2 secondes d'intervalle, en 30 secondes au plus ; après une recherche ratée ou partielle, les suivantes ont lieu 1, 5 puis 15 minutes plus tard, puis toutes les heures jusqu'à une recherche complète. Elle passe par le service DNS de Team Cymru (`origin.asn.cymru.com` en IPv4, `origin6.asn.cymru.com` en IPv6, puis `AS<n>.asn.cymru.com` pour le nom de l'opérateur). Les noms demandés contiennent l'adresse du nœud : le résolveur du système et Team Cymru la voient. C'est l'adresse que le nœud publie déjà dans sa fiche. Les réponses sont du DNS ordinaire, non authentifié : un résolveur sur le trajet peut les falsifier, et l'app signale alors un désaccord avec sa propre base d'adresses IP.

Le pays vient de la base d'adresses IP intégrée au nœud, celle-là même avec laquelle l'app et `barking census` le vérifient (DB-IP Lite, le `ipdb.bin` de l'app). Elle dit où se trouve l'adresse. Team Cymru donne le pays où le bloc d'adresses est enregistré, qui n'est pas toujours celui de l'adresse : un serveur OVH à Londres est dans un bloc enregistré au nom de la société française d'OVH, donc Cymru répond France. Le nœud ne garde le pays de Cymru que si sa base ne connaît pas l'adresse. La base est consultée une fois, au démarrage, sur le nœud lui-même : cette recherche n'envoie rien nulle part. L'opérateur et son numéro viennent toujours de Cymru.

Quand Team Cymru ne répond pas (ses serveurs ont déjà été vus en panne pendant des heures), le numéro de l'opérateur et le pays viennent de cette même base, qui contient aussi l'opérateur de chaque plage, et le bilan ne porte pas de nom d'opérateur : l'app n'en affiche alors aucun. Cette origine est partielle : le nœud continue d'interroger Cymru selon le calendrier ci-dessus, complète le nom dès qu'il répond, et ne remplace jamais une origine complète par une partielle. Une base qui ne connaît pas l'opérateur de l'adresse ne donne pas d'origine.

Sans adresse publique dans `[dht]`, rien n'est recherché. Avec `false`, le bilan ne contient pas d'origine.

### `probe_relays`

Relais de push dont le nœud vérifie le lien et indique l'état dans `Info`, sous la forme `identifiant@hôte:port`, une adresse IPv6 entre crochets. Par défaut : aucun, pas de vérification.

Toutes les 5 minutes, le nœud se connecte à chaque relais de la liste, vérifie son identité et referme la connexion, sans envoyer de réveil ; 8 relais sont vérifiés en même temps et un tour est interrompu au bout de 250 secondes. Un relais de push refuse les connexions tant que ses propres envois vers Apple échouent : `Ok` veut donc dire que le relais répond et que son lien avec APNs fonctionne. Un relais n'est marqué `Failing` qu'après avoir répondu au moins une fois depuis le démarrage du nœud ; tout relais absent de la liste est marqué `Unknown`.

Au plus 32 entrées et 4 hôtes par identifiant, essayés dans l'ordre. Les hôtes doivent être des noms DNS ou des adresses routables, sauf avec `[dht] allow_private_addrs = true`. L'identifiant est celui du relais (`barking-push keygen-node` l'affiche).

```toml
[info]
probe_relays = ["<identifiant du relais>@push.example.org:4434"]
```

La liste ne vient jamais des abonnements. `Info` est public : un état tiré des abonnements dirait à n'importe qui par quels relais passent les utilisateurs de ce nœud, et quand ils arrivent ou partent. La liste elle-même se voit de l'extérieur, puisque n'importe qui peut demander l'état d'un relais et lire `Ok` : n'y mettez que des relais dont vous acceptez qu'on vous voie vérifier l'état. Attendez-vous à des connexions QUIC sortantes (UDP) vers ces relais toutes les 5 minutes.

## [moderation]

Le bulletin de modération : la liste des identités que NakoCorp a exclues de Barking, signée par des clés intégrées au nœud et à l'app. Le nœud le récupère, le vérifie et le sert aux clients, qui ne contactent jamais le site de NakoCorp pour l'obtenir.

### `bulletin_url`

L'adresse HTTPS où le bulletin est récupéré. Par défaut : `https://www.nakocorp.com/moderation/bulletin.json`. Vide (`""`) : aucune récupération, le nœud ne sert pas de bulletin.

Le nœud le récupère au démarrage, puis toutes les 15 minutes, et garde en mémoire le dernier accepté ; un redémarrage le récupère à nouveau. Un bulletin n'est accepté que s'il est signé par une clé intégrée et qu'il n'est pas plus ancien que celui détenu. Une récupération qui échoue (y compris un fichier vide, comme un relais de CDN peut en servir un moment après un déploiement), ou un bulletin qui ne se vérifie pas, conserve le précédent et écrit une ligne de journal avec la raison, jamais l'adresse. Le nœud réessaie alors plus tôt : après 1, 2, 4 et 8 minutes, puis toutes les 15 minutes. Les clients demandent le bulletin sur des connexions déjà ouvertes ; le nœud répond depuis la mémoire et n'écrit rien sur celui qui demande. L'hébergeur du site voit l'adresse du nœud, qu'un nœud doté de `[dht] public_addr` publie déjà.

```toml
[moderation]
bulletin_url = "https://www.nakocorp.com/moderation/bulletin.json"
```

## [relay_lists]

Les listes de relais signées : des relais qu'un client essaie quand aucun de ceux qu'il connaît ne répond. Le nœud télécharge les listes, les vérifie et les sert aux clients. Il ne s'en sert pas lui-même : ses points d'entrée restent la liste intégrée et `[dht] bootstrap`. Voir [Sécurité](../security/index.md#la-liste-de-relais-signée).

> [!NOTE]
> Cette version ne fait encore confiance à aucun signataire : le nœud ne télécharge rien et ne sert aucune liste, quoi que dise cette section. Cela commence avec la version qui contient la clé d'un signataire.

### `urls`

Les adresses où télécharger les listes, en HTTPS seulement. Par défaut : absent, les adresses intégrées pour chaque signataire auquel cette version fait confiance.

- **D'autres adresses** remplacent celles qui sont intégrées, par exemple celles d'une copie que vous hébergez. Les signataires restent les mêmes : une liste signée par une autre clé est refusée.
- **Une liste vide** (`urls = []`) coupe la fonction : aucun téléchargement, et aucune liste servie, pas même une liste enregistrée auparavant.

```toml
[relay_lists]
urls = []
```

Le nœud télécharge chaque adresse au démarrage, puis toutes les heures. Un téléchargement qui échoue, ou une liste refusée (signature, dates, numéro plus ancien), conserve la liste précédente et écrit une ligne de journal avec la raison, jamais l'adresse. Le nœud réessaie alors plus tôt : après 1, 2, 4, 8, 16 et 32 minutes, puis toutes les heures. Il garde la dernière liste de chaque signataire en mémoire et dans son répertoire de données (`relay-list-<identifiant de clé>.json`) : un redémarrage pendant une panne du site la sert encore. Une liste expirée n'est plus servie. Le nœud n'écrit rien sur celui qui demande une liste. L'hébergeur du site voit l'adresse du nœud, qu'un nœud doté de `[dht] public_addr` publie déjà.

## Pour la suite

- [Réseau](network.md), pour rejoindre la table de hachage.
- [Dépannage](troubleshooting.md#erreurs-de-configuration), pour les messages que produit une valeur erronée.
