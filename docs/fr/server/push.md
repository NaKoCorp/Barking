---
title: Relais de push
description: Ce que fait barking-push, comment les nœuds le joignent, ce que lui et Apple voient, et comment le configurer, le lancer et le répliquer.
---

`barking-push` réveille les iPhone par le service de notifications d'Apple (APNs) quand un message les attend. C'est un programme distinct du nœud, et sans état : il ne stocke rien et ne garde que des compteurs en mémoire. Vous n'en avez besoin que si vous compilez vous-même l'app iPhone, car le relais de push de l'app est fixé à la compilation.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Les relais voient l'adresse IP des clients qui s'y connectent, et le relais de push voit le jeton de notification de chaque appareil qu'il réveille. Voir [Sécurité](../security/index.md#le-chemin-des-notifications-iphone).

## Le trajet d'un réveil

<!-- figure: wake-path -->

1. **L'app s'abonne.** Elle scelle le jeton APNs de l'appareil avec la clé de scellement publique du relais de push, une clé hybride X25519 et ML-KEM-768, et dépose ce jeton scellé sur le nœud qui tient sa boîte aux lettres, avec l'identifiant et l'adresse du relais de push. Le nœud ne peut pas ouvrir le jeton.
2. **Un message arrive.** Quand un paquet arrive dans une boîte abonnée, le nœud se connecte au relais de push désigné par l'abonnement et lui remet le jeton scellé, au plus une fois par minute et par abonnement.
3. **Le relais de push l'ouvre.** Avec sa clé de scellement, il lit le jeton de l'appareil, l'environnement APNs (production ou sandbox), un jour d'expiration et le motif : un message, ou un accusé de réception.
4. **Apple réveille le téléphone.** Le relais de push envoie à APNs une alerte pour un message (son texte est une chaîne fixe que l'app traduit) ou une notification silencieuse en arrière-plan pour un accusé de réception. APNs l'abandonne si le téléphone reste hors ligne une heure.
5. **Le téléphone va chercher le message.** L'app relève et déchiffre elle-même le paquet sur les relais. La notification ne contient rien du message.

Le relais de push n'accepte de réveils que des nœuds, sur une connexion qui présente un certificat de nœud. Le nœud reçoit `Ok` quoi qu'il arrive à la notification du côté de l'appareil : il n'apprend rien de l'appareil. Il ne reçoit `NodeFull` que si le relais lui-même a perdu un jeton (budget dépassé, relais saturé, en retrait ou à l'arrêt), et remet alors le lot à une autre adresse du nom.

## Ce que voit chacun

- **Le nœud** voit un jeton scellé et le relais de push à appeler. Il n'apprend aucun jeton d'appareil.
- **Le relais de push** voit le jeton de l'appareil, l'environnement, le motif (message ou accusé de réception), le moment de chaque réveil ainsi que l'adresse IP et l'identifiant du nœud qui l'envoie. Il ne voit ni la boîte aux lettres ni aucun paquet. Il n'écrit ni adresse, ni jeton, ni boîte aux lettres dans ses journaux, et ne stocke rien.
- **Apple** voit qu'un appareil de l'app est réveillé, quand, et si c'est pour un message ou un accusé de réception, ainsi que l'adresse et les identifiants du relais de push. Il ne voit aucun contenu.

Comme pour les relais, vous ne pouvez pas vérifier ce que fait tourner le relais de push de quelqu'un d'autre.

## Comment les nœuds joignent le relais de push

Il n'y a rien à configurer sur un nœud pour les réveils : chaque abonnement désigne son relais de push, sous la forme `identifiant@hôte:port`. Le nœud :

- résout le nom DNS à chaque réveil, si bien que l'adresse du relais peut changer derrière un nom stable ;
- n'appelle que des adresses publiques, sauf si son `[dht] allow_private_addrs` est actif ;
- vérifie l'identité du relais d'après son identifiant, comme les clients le font avec les nœuds ;
- essaie l'adresse suivante du nom quand un relais refuse ou ne répond pas.

L'opérateur d'un nœud peut couper les réveils avec `[wake] enabled = false`, et lister des relais de push dans `[info] probe_relays` pour indiquer l'état de leur lien. Voir [Configuration](configuration.md#wake).

## Côté app

Le relais de push est fixé à la compilation de l'app iPhone, par cinq valeurs de `apple/Local.xcconfig` (voir [`apple/Local.xcconfig.example`](../../../apple/Local.xcconfig.example)) :

```text
BARKING_RELAY_HOST = relay.example.org
BARKING_RELAY_PORT = 4434
BARKING_RELAY_ID = <52-character base32 node identifier>
BARKING_RELAY_SEAL_ID = 3
BARKING_RELAY_SEAL_PUBLIC = <2432 hex characters>
```

Sans elles, les notifications restent coupées dans ce build. `BARKING_RELAY_ID` est ce qu'affiche `barking-push keygen-node` ; `BARKING_RELAY_SEAL_PUBLIC` est ce qu'affiche `barking-push seal-keygen` ou `barking-push seal-public`, et `BARKING_RELAY_SEAL_ID` est l'identifiant de cette clé dans `seal_keys`. Une clé de 64 caractères, d'une version antérieure au scellement hybride, laisse les notifications coupées dans ce build. Changer d'hôte, de clé de relais ou de clé de scellement impose un nouveau build de l'app : préférez un nom DNS stable à une adresse IP.

## Faire tourner le relais avec Docker Compose

`scripts/stack-init.sh --relay` crée les clés, écrit la configuration et affiche les lignes de `Local.xcconfig`. Voir [Docker Compose](compose.md#lancer-un-nœud-et-le-relais-de-push).

## Faire tourner le relais avec systemd

Il vous faut le binaire statique `barking-push` d'une release vérifiée, la clé d'authentification APNs (`.p8`) de l'app avec son identifiant de clé, et l'identifiant d'équipe Apple. L'unité est [`docs/deploy/barking-push.service`](../../deploy/barking-push.service) ; l'exemple de configuration est [`docs/deploy/barking-push.toml.example`](../../deploy/barking-push.toml.example).

1. **Créez l'utilisateur et installez le binaire.**

   ```sh
   useradd --system --home-dir /var/lib/barking-push --shell /usr/sbin/nologin barking-push
   install -m 0755 barking-push /usr/local/bin/barking-push
   install -d -m 0750 -o root -g barking-push /etc/barking-push
   ```

2. **Créez l'identité du relais.** La commande affiche l'identifiant à mettre dans `BARKING_RELAY_ID` :

   ```sh
   barking-push keygen-node --out /etc/barking-push/node.key
   ```

   ```text
   Searching for an identity (20-bit puzzle, a few seconds)...
   node id : 5KY5TGUMOMQSVLXFYOG547LQUH3LQZYSCGEZQMHKBYGKAL7NL73Q
   ```

3. **Créez la clé de scellement.** La commande affiche sa moitié publique en hexadécimal (1 216 octets, 2 432 caractères), pour `BARKING_RELAY_SEAL_PUBLIC` ; `barking-push seal-public --key /etc/barking-push/seal3.key` l'affiche de nouveau plus tard. Son identifiant est l'`id` que vous lui donnez dans `seal_keys`, pour `BARKING_RELAY_SEAL_ID` :

   ```sh
   barking-push seal-keygen --out /etc/barking-push/seal3.key
   ```

   Commencez à 3, pas à 1 ni à 2 : ces identifiants appartenaient aux clés de scellement X25519 des versions précédentes, et l'identifiant seul indique au relais avec quelle clé un jeton a été scellé.

4. **Installez la clé APNs et confiez les secrets à l'utilisateur du service.**

   ```sh
   install -m 0600 AuthKey_XXXXXXXXXX.p8 /etc/barking-push/apns.p8
   chown barking-push /etc/barking-push/*.key /etc/barking-push/apns.p8
   ```

5. **Installez la configuration.** Copiez l'exemple dans `/etc/barking-push/barking-push.toml` et remplissez `[apns]`. Si un nœud tourne sur la même machine, changez le port de `listen`, par exemple pour 4434.

   ```sh
   install -m 0644 barking-push.toml /etc/barking-push/barking-push.toml
   ```

6. **Installez et démarrez l'unité.**

   ```sh
   install -m 0644 barking-push.service /etc/systemd/system/
   systemctl daemon-reload && systemctl enable --now barking-push
   ```

La machine doit disposer d'un magasin de certificats racines (Debian et Ubuntu : `apt install ca-certificates`), ou de `SSL_CERT_FILE` ou `SSL_CERT_DIR` définis par `Environment=` dans l'unité : le relais vérifie le certificat TLS d'Apple avec ce magasin et refuse de démarrer sans lui.

Pour vérifier l'installation : `systemd-analyze verify` n'affiche rien, `systemd-analyze security barking-push.service` indique une exposition nettement sous 5.0, `journalctl -u barking-push -n 20` montre `relay <identifiant> started` puis les compteurs périodiques, et `stat -c '%a %U' /etc/barking-push/*.key /etc/barking-push/apns.p8` affiche `600` et `barking-push` pour chaque fichier. L'unité ne laisse le relais écrire nulle part : il lit ses clés dans `/etc` et ne garde rien.

## Configuration

`barking-push run --config <fichier>` lit un fichier TOML. Une clé inconnue arrête le relais au démarrage. Chaque fichier de clé doit être un fichier ordinaire en mode `0600` (aucun accès pour le groupe ni les autres), sinon le relais refuse de démarrer.

## Premier niveau

Les clés placées avant toute table.

| Clé | Par défaut | Rôle |
|---|---|---|
| `listen` | `["[::]:4433"]` | Adresses UDP pour QUIC, sous la forme `ip:port` (sans résolution de nom). Sous Linux, `[::]` accepte aussi l'IPv4 quand `net.ipv6.bindv6only=0` ; sinon, listez les deux familles. Compose utilise 4434. |
| `node_key_file` | obligatoire | L'identité Ed25519 du relais, au format des clés de nœud, créée par `barking-push keygen-node`. |
| `seal_keys` | obligatoire | Les clés hybrides (X25519 et ML-KEM-768) avec lesquelles les clients scellent les jetons : une, ou deux pendant un changement de clé (la nouvelle et la précédente), sous la forme `{ id = <n>, file = "<chemin>" }`. Chaque fichier contient `BKPS3` suivi d'un secret de 32 octets, créé par `barking-push seal-keygen`. Les identifiants doivent être distincts, et ne pas reprendre 1 ni 2, ceux des anciennes clés X25519. Un fichier brut de 32 octets, d'une version précédente, est refusé : créez de nouvelles clés, jamais dérivées des anciennes, puis détruisez les anciens fichiers (`shred -u`) et leurs sauvegardes. |
| `apns_environments` | `["Production"]` | Les environnements APNs que sert ce relais : `"Production"`, `"Sandbox"`, ou les deux. Un jeton scellé pour un autre environnement compte comme `invalid` et ne part jamais chez Apple. Ne listez `"Sandbox"` que sur un relais destiné aux builds de développement. |
| `max_connections` | `10000` | Connexions QUIC simultanées, tous pairs confondus. Un cinquième est réservé aux nœuds. |
| `max_connections_per_ip` | `16` | Connexions simultanées par adresse IPv4, ou par /64 IPv6. Les groupes plus larges ont des plafonds fixes : 64 par /24 IPv4 ou /56 IPv6, 256 par /48 IPv6, et 16 par nœud. |
| `log_interval_secs` | `60` | Secondes entre deux lignes de compteurs dans le journal. |

## [apns]

| Clé | Par défaut | Rôle |
|---|---|---|
| `team_id` | obligatoire | L'identifiant d'équipe développeur Apple (le `iss` du JWT). |
| `key_id` | obligatoire | L'identifiant de la clé d'authentification APNs (le `kid` du JWT). |
| `topic` | obligatoire | L'identifiant de bundle de l'app (`apns-topic`). |
| `key_file` | obligatoire | La clé d'authentification APNs téléchargée chez Apple (`.p8`, PEM PKCS#8), en mode `0600`. |
| `production_url` | `https://api.push.apple.com` | Point d'accès APNs de production. HTTPS uniquement ; à changer pour des essais seulement. |
| `sandbox_url` | `https://api.sandbox.push.apple.com` | Point d'accès APNs sandbox, utilisé par les builds de développement de l'app. HTTPS uniquement. |

## Limites et disponibilité

- **Par appareil.** Au plus 6 notifications d'affilée, puis 1 toutes les 10 secondes, et 60 sur toute heure glissante. Le relais tient ce compte sur un hachage du jeton de l'appareil, jamais sur le jeton lui-même, et en mémoire seulement.
- **Par jeton scellé.** Un même jeton scellé est envoyé au plus une fois par minute, 2 fois d'affilée et 20 fois par heure, pour qu'un nœud qui rejoue un jeton ne puisse pas épuiser le quota de l'appareil.
- **Par expéditeur.** Les jetons scellés sont comptés par adresse IPv4 et par /24, par /64, /56 et /48 IPv6, et par nœud, avant d'être ouverts ; le groupe le plus strict s'applique. Un /64 ou un nœud peut en remettre 200 par seconde (400 d'affilée), un /56 400 et un /48 800, et le relais entier en prend 4 000, dont 1 000 réservés aux petits expéditeurs. Au-delà, les jetons sont écartés sans être ouverts.
- **En vol.** Au plus 256 envois simultanés vers Apple, et 32 par groupe d'expéditeurs ; un envoi qui dure plus de 30 secondes compte comme un échec.
- **Connexions.** Pas de datagrammes QUIC, des tampons bornés, et chaque connexion est fermée au bout de 10 minutes ; le nœud se reconnecte.
- **Mise en retrait.** Après 5 échecs de suite imputables au relais lui-même (pas de réponse, identifiants refusés, erreur des serveurs APNs), ou de tels échecs pendant une minute, le relais compte cet environnement APNs comme défaillant. Quand tous les environnements de `apns_environments` sont défaillants, il refuse les nouvelles connexions et écrit `relay unavailable: APNs failing`. Les nœuds essaient alors une autre adresse du nom. Il interroge chaque environnement défaillant toutes les 30 secondes et écrit `relay available again` dès qu'Apple accepte de nouveau ses requêtes. Les erreurs liées à un jeton d'appareil ne comptent pas.
- **Arrêt.** À l'arrêt, le relais refuse les nouvelles connexions et laisse finir les envois en cours, 10 secondes au plus.

## Journaux

Le relais écrit ses compteurs toutes les `log_interval_secs` secondes. Un relais qui démarre et s'arrête sans trafic :

```text
 INFO barking_push: relay 5KY5TGUMOMQSVLXFYOG547LQUH3LQZYSCGEZQMHKBYGKAL7NL73Q started
 INFO barking_push::stats: relay stats available=true wakes_in=0 over_budget=0 invalid=0 expired=0 limited=0 replayed=0 shed=0 sent=0 unregistered=0 failed=0 refused_unavailable=0
 INFO barking_push::server: stopping: draining in-flight pushes
 INFO barking_push::stats: relay stats available=true wakes_in=0 over_budget=0 invalid=0 expired=0 limited=0 replayed=0 shed=0 sent=0 unregistered=0 failed=0 refused_unavailable=0
 INFO barking_push: relay stopped
```

| Compteur | Signification |
|---|---|
| `available` | `false` pendant que le relais est en retrait. |
| `wakes_in` | Jetons scellés reçus des nœuds. |
| `over_budget` | Écartés sans être ouverts : l'expéditeur, ou le relais entier, a dépassé son budget. |
| `invalid` | Impossibles à ouvrir : données invalides, scellés avec une clé que le relais n'a pas, ou pour un environnement APNs qu'il ne sert pas. |
| `expired` | Ouverts, mais leur jour d'expiration est passé. |
| `limited` | Écartés par la limite par appareil. |
| `replayed` | Écartés parce que le même jeton scellé a été envoyé trop récemment ou trop souvent. |
| `shed` | Écartés faute de place pour un envoi (256 en tout, 32 par groupe d'expéditeurs). |
| `sent` | Acceptés par Apple. |
| `unregistered` | Apple indique que le jeton de l'appareil n'est plus valable. |
| `failed` | Autres échecs. |
| `refused_unavailable` | Refusés sans être ouverts pendant la mise en retrait. |

Quand des envois échouent, des lignes supplémentaires comptent les réponses d'Apple par code HTTP, comme `apns errors code=403 count=2`. Aucune ligne ne contient d'adresse, de jeton ni de boîte aux lettres.

## Changer de clé de scellement

Rien n'est automatisé. Avec deux clés listées, le relais ouvre les jetons scellés avec l'une ou l'autre.

1. **Créez la nouvelle clé.** `barking-push seal-keygen --out /etc/barking-push/seal4.key` (avec Compose : `docker compose -f deploy/compose.yaml --profile relay run --rm --entrypoint /barking-push relay seal-keygen --out /var/lib/barking-push/seal4.key`). La commande affiche la nouvelle clé publique.
2. **Listez les deux clés** dans `seal_keys`, la nouvelle avec un identifiant qu'aucune clé n'a utilisé (4 après 3), et redémarrez le relais.
3. **Publiez un build de l'app** avec les nouveaux `BARKING_RELAY_SEAL_ID` et `BARKING_RELAY_SEAL_PUBLIC`.
4. **Retirez l'ancienne clé** une fois expirés les builds qui la portent.

## Répliques

Le relais de push peut tourner sur plusieurs serveurs derrière un même nom DNS. Toutes les répliques ont la même identité de relais et les mêmes clés de scellement, si bien que l'app n'a rien à changer ; chacune a son propre nœud, et partage la clé APNs des autres ou a la sienne. Les nœuds passent d'une adresse du nom à la suivante : une réplique en retrait ou à l'arrêt refuse les connexions, et le nœud essaie alors la suivante.

### Ajouter une réplique

Le nouveau serveur doit avoir Docker Engine, un utilisateur du groupe `docker` que vous joignez en `ssh` sans saisir de mot de passe, et encore ni relais ni nœud. Il peut partager la clé APNs des autres (passez les mêmes `--apns-key` et `--key-id`) ou avoir la sienne : créez-lui alors une nouvelle clé dans le compte développeur Apple, pour que la révocation de la clé d'une réplique laisse les autres en marche. Depuis votre clone, avec la release vérifiée dans `dist/` :

```sh
scripts/relay-replica.sh --from relay1 --to relay2 \
  --public-addr <ipv4-publique>:4433 --public-addr '[<ipv6-publique>]:4433' \
  --apns-key ~/.apple/AuthKey_KLMNO12345.p8 --team-id ABCDE12345 --key-id KLMNO12345 \
  --version <version>
```

`--from` et `--to` sont des destinations ssh (`utilisateur@hôte` ou un alias de `~/.ssh/config`) ; les deux serveurs gardent le déploiement dans `~/barking`. `--key-id` est l'identifiant de la clé APNs qu'utilise la réplique. Le script :

1. vérifie la release pour l'architecture de la cible, les clés de relais de la source, et l'absence de `barking_relay-secrets` et de `barking_node-data` sur la cible ; il ne change rien si une vérification échoue ;
2. copie `deploy/compose.yaml`, `docker/` et la release dans `~/barking` sur la cible, et y écrit `deploy/.env` et les deux fichiers de configuration ;
3. construit les images et crée une nouvelle identité de nœud ;
4. transfère `node.key` et les fichiers `seal*.key` du volume de la source vers celui de la cible, sans passer par le disque de votre machine, puis vérifie qu'ils ont le même SHA-256 sur les deux serveurs (seules les sommes transitent) ;
5. installe la clé APNs, démarre le nœud et le relais, et attend que le relais cible écrive son identité.

La source est seulement lue : son relais continue de tourner. Si une étape échoue après les vérifications, le script retire ce qu'il a créé sur la cible ; si cela échoue aussi, il affiche les commandes à lancer à la main sur la cible. Il se termine par les enregistrements DNS à ajouter. Ajoutez-les une fois le relais lancé, gardez-les en DNS seul (sans proxy) avec un TTL de 60 secondes, et ouvrez en entrée les ports UDP 4434 (relais) et 4433 (nœud) sur chaque réplique.

### Mettre à jour sans interruption

Placez la release vérifiée dans `~/barking/dist` sur le serveur et réglez `BARKING_VERSION` dans `~/barking/deploy/.env`. Puis, une réplique à la fois :

1. **Retirez-la du nom.** Supprimez ses enregistrements A et AAAA et attendez le TTL (60 secondes).
2. **Mettez-la à jour.** `docker compose -f ~/barking/deploy/compose.yaml --profile relay up -d --build`. Le relais termine ses envois en cours avant de s'arrêter.
3. **Vérifiez le journal.** `docker compose -f ~/barking/deploy/compose.yaml --profile relay logs relay` doit montrer `relay … started` avec le même identifiant, puis des lignes `relay stats` avec `available=true`.
4. **Remettez les enregistrements.**

Mettez d'abord à jour vos nœuds, puis les relais, une réplique après l'autre.

### Retirer une réplique

1. **Retirez-la du nom.** Supprimez ses enregistrements et attendez le TTL.
2. **Arrêtez seulement le conteneur du relais.** Le nœud du serveur continue de tourner :

   ```sh
   docker compose -f ~/barking/deploy/compose.yaml --profile relay stop relay
   docker compose -f ~/barking/deploy/compose.yaml --profile relay rm -f relay
   ```

3. **Supprimez ses clés de relais.** `docker volume rm barking_relay-secrets`.
4. **Révoquez sa clé APNs** dans le compte développeur Apple, sauf si d'autres répliques la partagent.

### Changer de clé de scellement sur les répliques

Appliquez le [changement de clé](#changer-de-clé-de-scellement) sur chaque réplique, avec la même nouvelle clé, avant de publier le build de l'app qui la porte. Créez la clé sur une réplique, puis transférez-la aux autres de conteneur à conteneur par ssh, pour qu'elle ne passe jamais par votre disque :

```sh
k=seal4.key
ssh relay1 docker run --rm --network none -v barking_relay-secrets:/v:ro alpine tar -C /v -cf - "$k" \
  | ssh relay2 docker run --rm -i --network none -v barking_relay-secrets:/v alpine \
      sh -c "'tar -C /v --numeric-owner -xpf - && chown 65532:65532 /v/$k && chmod 600 /v/$k'"
```

Vérifiez que chaque réplique détient les mêmes clés ; les lignes doivent être identiques partout :

```sh
for h in relay1 relay2; do
  echo "== $h"
  ssh "$h" docker run --rm --network none -v barking_relay-secrets:/v:ro alpine sh -c "'cd /v && sha256sum node.key seal*.key'"
done
```

Ensuite seulement, listez la nouvelle clé dans `deploy/config/barking-push.toml` et redémarrez le relais, une réplique à la fois.

### Une réplique compromise

Toutes les répliques partagent une même identité : si un serveur est compromis, l'identité l'est partout.

1. **Révoquez sans attendre la clé APNs de cette réplique.**
2. **Créez une nouvelle identité de relais et une nouvelle clé de scellement,** et installez-les sur chaque réplique.
3. **Publiez un nouveau build de l'app** avec les nouvelles valeurs.

### Limites par réplique

Les limites par appareil et par expéditeur vivent dans la mémoire de chaque réplique. Avec N répliques, un appareil ou un nœud peut obtenir jusqu'à N fois la limite au total. Les limites protègent chaque serveur, et N reste petit.

## Pour la suite

- [Dépannage](troubleshooting.md#relais-de-push), pour les messages d'erreur du relais.
- [Référence](reference.md#barking-push-run), pour ses commandes.
