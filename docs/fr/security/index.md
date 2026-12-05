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
- Le relais de push voit le jeton de notification de votre appareil et quand il est réveillé. Il ne stocke rien et n'écrit dans ses journaux ni adresse, ni boîte aux lettres, ni jeton.
- Apple voit que votre téléphone est réveillé, et quand, sous au plus deux étiquettes par appareil et par jour (messages et accusés de réception), qui ne désignent aucune boîte aux lettres. La notification ne contient rien du message : le téléphone va chercher le paquet et le déchiffre lui-même.

## GIF, stickers, clips et mèmes (iPhone, désactivés par défaut)

L'app peut afficher des GIF, stickers, clips et mèmes de Klipy, une entreprise américaine. Ils restent désactivés tant que vous n'avez pas accepté un avertissement dans **Réglages › Médias**, et ne fonctionnent que dans les builds qui contiennent une clé Klipy. Une fois activés, le téléphone se connecte directement à Klipy : Klipy reçoit votre adresse IP, qui révèle votre position approximative, vos recherches, et les éléments que vous envoyez et affichez, et quand. En recoupant ces demandes, Klipy peut deviner avec qui vous les échangez. Vos messages et vos contacts restent chiffrés et ne sont jamais envoyés à Klipy : un message qui contient un GIF ne porte que l'identifiant Klipy de l'élément et sa taille, scellés comme tout autre message. Barking ne contrôle pas ce que Klipy fait de ces données.

- **Le réglage est partagé.** L'activer ou le désactiver vaut pour tous vos appareils liés.
- **Désactivé, aucun contact.** Tant qu'il est désactivé, Barking ne contacte jamais Klipy, et un GIF reçu s'affiche comme un emplacement vide.
- **Chargement.** Avec **Charger automatiquement** désactivé (le réglage par défaut), chaque élément d'une conversation n'est demandé que quand vous le touchez.
- **Transparence** compte, jour par jour, combien de fois ce téléphone a contacté Klipy, sans ce qui a été cherché ou affiché.

## La chaîne de release

Aucune clé de mainteneur ne signe une release. Binaires et images sont produits par le workflow de release sur GitHub, qui les atteste. GitHub est donc la racine de confiance des sommes de contrôle et des attestations, et la compilation reproductible sert de contre-vérification : n'importe qui peut recompiler une release depuis son tag et doit obtenir les mêmes octets. Voir [Vérifier une release](verify.md).

Une app installée depuis l'App Store ne peut pas être comparée au code source : Apple chiffre et re-signe chaque binaire.

## Pas encore couvert

- Un audit de sécurité externe.
- Le masquage de l'adresse IP des clients vis-à-vis des relais (Tor ou un mixnet). C'est ce qui empêcherait un relais de relier l'adresse qui dépose un paquet à celle qui vient le chercher.
- Des mises à jour automatiques et authentifiées.

Pour signaler une faille, voir [Signaler une faille](report.md).
