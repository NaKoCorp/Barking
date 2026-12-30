---
title: Sécurité
description: Le modèle de menace de Barking, ce que chaque acteur peut voir ou faire, de votre appareil aux relais, au relais de push, à Apple et aux releases.
---

Cette page décrit qui manipule quoi dans Barking, et ce que chacun peut apprendre ou faire. C'est la référence derrière la page plus courte [Limites](../start/limits.md).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Les relais voient l'adresse IP des clients qui s'y connectent. Ne vous en servez pas pour des communications sensibles.

<!-- figure: trust-boundaries -->

Quatre frontières comptent : vos appareils, qui détiennent les clés ; les relais, qui détiennent des paquets scellés ; le chemin des notifications par Apple, qui ne sert qu'à réveiller les iPhone ; et la chaîne de release, qui produit les binaires que vous lancez.

## Cryptographie

- **Ouverture de session.** PQXDH : des accords de clés X25519 combinés à une encapsulation ML-KEM-768, si bien qu'enregistrer le trafic aujourd'hui puis casser X25519 plus tard ne suffit pas à le lire.
- **Messages.** Un Double Ratchet à en-têtes chiffrés : chaque message a sa propre clé, et les clés avancent au fil de la conversation.
- **Premier message.** Le message PQXDH est lui-même scellé pour la clé du destinataire, par un scellement hybride X25519 et ML-KEM-768 : les relais ne voient pas la clé d'identité de l'expéditeur, même s'ils cassent X25519 plus tard.
- **Renouvellement des clés.** Chaque appareil renouvelle sa pré-clé signée et sa clé ML-KEM tous les 7 jours (l'app quand elle est au premier plan, le client en ligne de commande à chaque `barking sync`), garde les anciennes 30 jours, puis les détruit. Les contacts apprennent les nouvelles clés d'eux-mêmes. Une carte de plus de 37 jours ne sert plus à ouvrir une session.
- **Identité.** Des clés Ed25519. La clé racine est tirée de la phrase de récupération de 24 mots et signe le certificat de chaque appareil ainsi que la liste des appareils.
- **Connexions aux relais.** QUIC, avec TLS 1.3 pour la poignée de main et uniquement le groupe hybride `X25519MLKEM768`, sans repli sur X25519 seul. Un client n'accepte un relais que si sa clé correspond à l'identifiant de nœud attendu ; aucune autorité de certification n'intervient.
- **Pas post-quantique.** Les signatures (Ed25519), le Double Ratchet une fois la session ouverte, la clé de la Secure Enclave qui enveloppe la clé de la base sur iPhone (P-256), et les connexions vers Apple et Klipy, que Barking ne maîtrise pas. Les clés de secours, dérivées de la phrase de récupération, ne changent pas.
- **Pas de versions précédentes.** Cette version ne communique pas avec les apps, relais ou bases locales des versions antérieures à ces changements : une base antérieure est traitée comme absente, et les cartes et invitations faites avant sont refusées.

## Vos appareils

Vos appareils sont le seul endroit où les messages existent en clair, et où vivent les clés.

- **Stockage.** Une base SQLCipher chiffrée. Le client en ligne de commande dérive sa clé de votre phrase de passe avec Argon2id (64 Mio, 3 passes). L'app iPhone garde la clé de sa base dans le trousseau, accessible après le premier déverrouillage et sur cet appareil seulement, enveloppée par une clé de la Secure Enclave quand le téléphone en a une.
- **La clé racine sur iPhone.** La graine de la clé racine est scellée, par un scellement hybride X25519 et ML-KEM-768, pour une clé qui exige Face ID ou le code de l'appareil : ni une base volée, ni l'extension de notifications ne peuvent l'ouvrir.
- **La phrase de récupération.** Qui la détient détient votre identité. Gardez-la hors ligne.
- **Un appareil compromis** (logiciel malveillant, téléphone déverrouillé entre d'autres mains) sort du périmètre : il voit ce que vous voyez.

## Contacts

Une carte de contact est signée par la clé racine de son propriétaire. Cela ne prouve pas qu'elle vient de la personne que vous croyez. Le **code de sécurité**, 12 groupes de 5 chiffres calculés à partir des deux empreintes, le prouve : comparez-le en personne ou par un canal de confiance. Tant que vous ne l'avez pas fait, quelqu'un qui vous aurait remis une fausse carte pourrait lire ce que vous lui envoyez.

## Relais

Un relais stocke des paquets scellés et les remet. Il ne peut ni les lire ni en falsifier le contenu, mais il voit :

- l'adresse IP de chaque client, pendant qu'il est connecté ;
- l'en-tête en clair de chaque paquet : nature (message ou accusé de réception), taille, nombre de sauts, identifiant de paquet, boîte aux lettres, date d'expiration ;
- les boîtes aux lettres qu'un client demande, et quand ;
- l'adresse IP qui dépose un paquet dans une boîte aux lettres et celle qui vient le chercher : un relais responsable de la boîte d'une conversation peut relier les deux, et donc savoir que deux adresses sont en contact (un client continue de demander chaque boîte quotidienne pendant 10 jours) ;
- qu'un accusé de réception répond à un message donné ;
- qu'un premier message attend une personne donnée, s'il détient aussi la carte de contact de cette personne.

Un relais peut aussi refuser des paquets, les perdre ou disparaître. Les paquets sont recopiés entre les nœuds responsables d'une boîte aux lettres, et un client tient un score de fiabilité pour chaque nœud et en essaie d'autres.

Le logiciel relais (`barking-node`) n'écrit jamais d'adresse IP dans ses journaux. Le relais de quelqu'un d'autre peut faire tourner un logiciel modifié : ce qu'il garde vous échappe.

## Le chemin des notifications (iPhone)

- L'app scelle son jeton de notification pour la clé hybride X25519 et ML-KEM-768 d'un relais de push (`barking-push`) et le dépose sur le relais qui tient sa boîte aux lettres. Ce relais ne peut pas ouvrir le jeton.
- Quand un paquet arrive, le relais transmet le jeton scellé au relais de push, au plus une fois par minute et par abonnement. Le relais de push, qui n'accepte de jetons que des relais, l'ouvre et demande au service de notifications d'Apple (APNs) de réveiller le téléphone.
- Le relais de push voit le jeton de notification de votre appareil, quand il est réveillé, et si c'est pour un message ou un accusé de réception. Il ne stocke rien et n'écrit dans ses journaux ni adresse, ni boîte aux lettres, ni jeton.
- Apple voit que votre téléphone est réveillé, et quand, sous au plus deux étiquettes par appareil et par jour (messages et accusés de réception), qui ne désignent aucune boîte aux lettres. La notification ne contient rien du message : le téléphone va chercher le paquet et le déchiffre lui-même.

## La liste de relais signée

Quand aucun des relais qu'un client connaît ne répond, il lui en faut d'autres à essayer. Il les prend dans une liste signée : 1 à 32 relais, chacun avec son identifiant et son adresse, signée en Ed25519 par un signataire dont la clé est intégrée à Barking. Une liste est valide 90 jours au plus.

> [!NOTE]
> La table des signataires est encore vide dans cette version (`SIGNERS` dans `crates/barking-proto/src/relay_list.rs`) : clients et relais ne demandent aucune liste et ne contactent aucun site pour en obtenir une. Ce qui suit commence avec la version qui contient un signataire.

- **Les relais transmettent la liste.** Ils la téléchargent, la vérifient et la servent. Après une synchronisation, un client en demande une plus récente à trois relais au plus, tirés au hasard, environ une fois par jour. Il vérifie lui-même la signature, les dates et le numéro : un relais ne peut ni modifier ni inventer une liste. Il peut seulement la taire, ou en servir une ancienne encore valide.
- **Le site n'est contacté que si aucun relais ne répond.** Le client essaie d'abord les relais de la liste qu'il détient. S'ils se taisent aussi, il télécharge la liste sur `www.nakocorp.com` : au plus toutes les 6 heures après une liste valide, et toutes les 15 minutes après un échec. L'app iPhone ne le fait que lorsqu'elle est ouverte, et s'arrête quand vous la quittez ; le client en ligne de commande que pendant `barking sync`.
- **Qui voit votre adresse IP.** GitHub, qui héberge le site, la voit et peut en déduire que vous utilisez Barking. La requête dit seulement `Barking`, sans identifiant, ni version, ni cookie, et ne suit aucune redirection. Votre réseau et votre résolveur DNS peuvent voir que l'appareil cherche `www.nakocorp.com`. Les relais de la liste que le client essaie voient votre adresse IP, comme tout relais.
- **L'interrupteur.** **Liste de secours**, dans l'onglet Réseau de l'app, est activé par défaut. Désactivé, le site n'est jamais contacté, et la liste ne vient que des relais. Désactivé pendant une recherche, il l'arrête. Il ne vaut que pour cet iPhone. `barking sync --no-web-list` fait de même pour une seule synchronisation.
- **Transparence** compte ces contacts, jour par jour, et garde ce compte 90 jours. Un téléchargement compte dès que le téléphone a ouvert une connexion, quel que soit celui qui a répondu. Un téléchargement coupé avant une réponse compte aussi, car il a pu quitter le téléphone : le site est resté muet, le temps était écoulé, ou un relais a répondu entre-temps. Ne comptent pas : un téléchargement sans réseau, un nom non résolu, une connexion refusée, ou fermée par l'autre bout pendant la mise en place du chiffrement.

Ce que la liste ne fait pas :

- **Un seul signataire pour l'instant : le mainteneur.** Rien ne contrebalance son choix : il peut favoriser ses propres relais, ou ne nommer que les siens. Un relais de la liste doit quand même prouver son identifiant quand le client s'y connecte, et ne peut rien lire de plus qu'un autre relais.
- **Les signataires ne changent qu'avec une nouvelle version.** Ajouter, remplacer ou retirer une clé demande une mise à jour de l'app, du client en ligne de commande et des relais.
- **Un réseau qui bloque tout l'UDP bloque aussi les relais de la liste.** Les clients ne joignent les relais qu'en UDP : la liste peut arriver, ses relais restent hors d'atteinte.
- **Le site peut être en panne ou bloqué**, comme les relais. Un client qui n'a pas de liste valide et ne joint ni l'un ni les autres n'a que les relais ajoutés à la main ou portés par la carte d'un contact.

## GIF, stickers, clips et mèmes (iPhone, désactivés par défaut)

L'app peut afficher des GIF, stickers, clips et mèmes de Klipy, une entreprise américaine. Ils restent désactivés tant que vous n'avez pas accepté un avertissement dans **Réglages › Médias**, et ne fonctionnent que dans les builds qui contiennent une clé Klipy. Une fois activés, le téléphone se connecte directement à Klipy : Klipy reçoit votre adresse IP, qui révèle votre position approximative, vos recherches, et les éléments que vous envoyez et affichez, et quand. En recoupant ces demandes, Klipy peut deviner avec qui vous les échangez. Vos messages et vos contacts restent chiffrés et ne sont jamais envoyés à Klipy : un message qui contient un GIF ne porte que l'identifiant Klipy de l'élément et sa taille, scellés comme tout autre message. Barking ne contrôle pas ce que Klipy fait de ces données.

- **Le réglage est partagé.** L'activer ou le désactiver vaut pour tous vos appareils liés.
- **Désactivé, aucun contact.** Tant qu'il est désactivé, Barking ne contacte jamais Klipy, et un GIF reçu s'affiche comme un emplacement vide.
- **Chargement.** Avec **Charger automatiquement** désactivé (le réglage par défaut), chaque élément d'une conversation n'est demandé que quand vous le touchez.
- **Transparence** compte, jour par jour, combien de fois ce téléphone a contacté Klipy, sans ce qui a été cherché ou affiché. Une demande compte dès que le téléphone a ouvert une connexion vers Klipy, quelle que soit la réponse ; une demande qui n'a jamais atteint Klipy (pas de réseau, nom de Klipy non résolu, connexion refusée) ne compte pas.

## Signalements, exclusions et timbre d'identité

- **Le cachet.** Quand un appareil scelle un message, il s'engage sur son contenu avec un sel frais et signe cet engagement avec sa clé d'appareil ; l'engagement voyage dans le message chiffré. Le destinataire le vérifie à la réception et le garde. Un signalement peut alors prouver à NakoCorp que l'appareil du contact a envoyé le texte signalé, à la date qu'il porte. **Coût : le déni.** Quiconque reçoit un message détient une preuve, transmissible à n'importe qui, de qui l'a écrit. La clé et le haché en clair d'une pièce jointe restent hors du signalement, pour qu'un signalement ne puisse pas confirmer un fichier deviné.
- **Le dossier de signalement.** Préparé sur l'appareil, jamais écrit sur le disque, et joint à un e-mail que la personne envoie elle-même. Il est encodé en postcard et scellé avec le sceau hybride X25519 et ML-KEM-768 pour la clé de modération de NakoCorp. Il contient la carte du contact signalé (avec le nom de ses appareils), l'empreinte du signaleur et jusqu'à 100 messages choisis. NakoCorp vérifie chacun avec `barking report open`. Les fournisseurs de messagerie voient le corps de l'e-mail en clair (le code du contact, le motif, la description), pas le fichier.
- **Le bulletin de modération.** Une liste JSON des identités exclues, un haché et une date par identité, signée en Ed25519 et publiée sur nakocorp.com. Les relais la récupèrent et la servent dans le protocole 8 ; les clients la demandent à trois relais au plus quand la leur a plus d'une heure, et gardent la plus récente valide. Les clés qui la signent sont livrées dans l'app ; une clé retirée est refusée pour toujours. **Coûts :** un pouvoir central (NakoCorp peut couper une identité de l'app officielle ; le bulletin et son historique sont publics, et une exclusion se conteste), une clé en ligne (elle signe dans la CI du site : compromettre ce dépôt permet d'exclure n'importe qui jusqu'au retrait de la clé ; une clé de réserve hors ligne la remplace) et des identifiants publiés (qui connaît une empreinte peut savoir si elle est exclue).
- **L'application.** La même vérification répond pour le blocage et l'exclusion : les paquets d'une identité exclue sont jetés sans accusé, et un appareil refuse d'envoyer à un contact exclu, ou d'envoyer quoi que ce soit quand sa propre identité est exclue. Seul ce que l'utilisateur envoie est refusé : le trafic propre au protocole (accusés, mises à jour de la carte de contact de l'appareil) part encore vers un contact exclu. Il ne porte rien de ce que l'utilisateur a écrit. Le journal de transparence note chaque bulletin appliqué et chaque paquet jeté pour exclusion, sans l'empreinte. Un client modifié peut ignorer le bulletin.
- **Le recours.** Une identité exclue conteste par e-mail avec une déclaration datée, signée par l'un de ses appareils avec son certificat, qui prouve qu'elle contrôle l'identité. NakoCorp répond sous 7 jours. Le recours porte la liste d'appareils signée de l'identité. Un appareil retiré depuis signe encore un recours valide avec une liste d'avant son retrait. Cet appareil a appartenu à l'identité, donc c'est bien l'identité exclue qui conteste. `barking appeal verify` donne l'entrée du bulletin visée par le recours ; NakoCorp la rapproche à la main de la source de l'exclusion.
- **Le timbre d'identité.** Argon2id sur la clé publique racine et un nonce, avec 8 Mio de mémoire, une passe, une voie, jusqu'à ce qu'assez de bits de tête soient à zéro : environ une minute sur le plus ancien iPhone pris en charge, parfois quatre. Il est dans la carte et se vérifie seul. **Coût : un coût d'entrée**, environ une minute avant la première demande de contact. Il donne un prix aux identités fabriquées en masse ; il ne rend pas une identité rare.
- **Le secret d'introduction.** Un secret de 16 octets dans la carte, partagé par tous vos appareils, entre dans le calcul de votre boîte d'introduction. Renouveler votre carte en tire un nouveau : qui a vu une ancienne carte ne trouve plus où vous laisser un premier message.

### Les clés de modération

Trois clés ont été créées lors de la cérémonie des clés (`scripts/moderation-key-ceremony.sh`). NakoCorp détient leurs parties privées ; leurs parties publiques figurent ci-dessous. L'identifiant d'une clé est fait des 8 premiers octets du SHA-256 de la clé publique, en hexadécimal.

| Clé | Rôle | Identifiant |
|---|---|---|
| Modération | Les fichiers de signalement lui sont scellés (X25519 + ML-KEM-768, 1216 octets) | `69f70909cf6ecbdc` |
| Bulletin | Signe chaque bulletin de modération, dans le déploiement du site (Ed25519) | `43d9b95e045eff10` |
| Réserve | Gardée hors ligne ; ne signe qu'un bulletin qui retire la clé de bulletin (Ed25519) | `91f6be137a901075` |

Clé de bulletin :

```text
a7fdf7d1be6d66c08417120d8da081f06f6281d4cf9a08a32c48bb7a48aa6cfe
```

Clé de réserve :

```text
7fefc93e248d3d38fa459915a18f0da92eae2afaaf6bf8c556e7c42a04c6d897
```

Clé de modération :

```text
c24b4b7c0579ebfd3df94094832af635730b25a07a28f7cefcfd5705ea45a34598163e8b824053d16c8299859feaa7f9945de590c91be3668530935fe51a000d3844fa7b2772baf06cb87de50494b3b33dca72ccc617e726419b505b59503a143aa421dc293f3a42cac095923594c6f5121f712312b7960bf195771307932a955ca2b17f7946b81abfb0158ac44a5de8902eddc8c133164c45535675fc7c9e31496fb17aa9576233d02be408512229368d83a069a30d1f7a7e2bfc2f36b07e385524e56aa3774a2012a81f90000928aa7fdd249cb5600a064a1cfdc46c3572a78a85c0bfaabff81605f64ab7985a635ec1852b6605d98638dc58b0ad2516125066f23ab02db96699691cefb98d7ef26a38141eb52121ab123656cc36f9f680b9405465a079af9940f31ca85453c8c1ec93d91a7d4f35a5f7eb625b67a77272aabcf905a013443a797ce599b4283b3fab316cad25cf43ac0b1cb4473c0bc786ccb7c91474ce610ca4f074654640296440e2b819f920105d7857d47ccf95330d0c2744a3911c5a6abd84e41456810df42a4e63187bc7eb2e6c9926d22a2223365c4b0070fd3264b3a2c24d0824a40cb1458b12a090532b235c762988ad402f9eca30fd9c5d245c0c5e2917fe0651d8fb25031b79f9e4217b58b8b64b43736ba48226553436ae00e86bef491ebb433b997945d6499fd32934da588c5fd380d3b0058ca44932b1161ab56620b650248007bccc11197b7ecfc6a8822ca60ef74e2ea249b5723ae0252422f70f0e7097983c684eda5dd8409e7f069ed5164678d752951b6a7b617106f8b792249fec8ab8dffa06a9db1517281144c02d70c7069d507a44e1c613d48ea778386e273378f02e7e21cbd2fa27c067b8cb83cdae92c37e91c36df4272be22f98307a968b721312933703cf54f9ce436acec8a7283bd624384110a383a8cf5305f41abd14804a4634430d1312fb1351409138af8bc1483a2ca22934d64618a7b5a34f4a1e4736b7f2d5ab74770f28250c556a6ffc32391c232bd44b8b9980af82585ca2456807281d957951110b31cc02ba12dc6842149de7e70165e13d9da11f81ca6799021e2f7c2a994bbb9d808a7025bf0a1436ca4a63dbd9a96794ae9013bf512b53a85a969fd5647d113a2aaa9db4a83e0167782152c89404871236b055f8b74ba63cef9319b25110415c60c26c5378a88b76cc942ffc3fb2b9a8b94709571b721f344707c69d4ad3ac1977a87cd659155abc121c9e01ba83e37583ba020025cb756fca9e4935491f7c8dfb1a2151c8b707f1093dbc1eb76a92bcd1aa1a87ad68d260ef8298ea928792a9b07b0c719d839882dc3f41d122966668e2780bd30aacada2943a89b8da0c776d98ce7777c0ed242c92760870ebae2279a7460425f7bc6104a41cfbe061cb1c60b0dccee458ae1e5487d2e1702ea274a6676cf9f41e7c88c992e5272d00390962ca8686b5d22c078f9bc75348706161c677e824ebe92f2f29594641a5fc994e6838b88bccaf479228ca9600dc12a056d17899769dbf818ed59926f7782deae058e7a30d46c821314085b2f86904a97c08e814ff050a9d5b89c54626865643f616ae7c9204c0bcc8a19b4323e0752e55afae62343ae499a0e833ecbb03749b42e9d99228f736a3c0c24c88a564efe001def7794c885fede98c436bee0859125c45340f88c28fb60d7139a2cd
```

Les clés de bulletin et de réserve sont intégrées à l'app, aux relais et à la CLI (`PINNED_KEYS` dans `crates/barking-packet/src/bulletin.rs`) ; la clé de modération est dans l'`Info.plist` de l'app iPhone (`BarkingModerationPublic`). Pour vérifier vous-même un identifiant :

```sh
printf '%s' <clé publique en hexadécimal> | xxd -r -p | shasum -a 256 | cut -c1-16
```

## La chaîne de release

Aucune clé de mainteneur ne signe une release. Binaires et images sont produits par le workflow de release sur GitHub, qui les atteste. GitHub est donc la racine de confiance des sommes de contrôle et des attestations, et la compilation reproductible sert de contre-vérification : n'importe qui peut recompiler une release depuis son tag et doit obtenir les mêmes octets. Voir [Vérifier une release](verify.md).

Une app installée depuis l'App Store ne peut pas être comparée au code source : Apple chiffre et re-signe chaque binaire.

## Pas encore couvert

- Un audit de sécurité externe.
- Le masquage de l'adresse IP des clients vis-à-vis des relais (Tor ou un mixnet). C'est ce qui empêcherait un relais de relier l'adresse qui dépose un paquet à celle qui vient le chercher.
- Des mises à jour automatiques et authentifiées.

Pour signaler une faille, voir [Signaler une faille](report.md).
