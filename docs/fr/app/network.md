---
title: Réseau
description: L'onglet Réseau de l'app iPhone, de l'état des relais et de Synchroniser aux paquets en attente, les relais qui ne répondent pas, la liste de secours, et comment ajouter, partager, retirer ou bloquer un relais.
---

L'onglet Réseau montre comment circulent vos messages : si le réseau répond, ce qui attend de quitter cet iPhone, et quels relais l'app utilise. Les relais gardent vos messages scellés le temps que vos contacts viennent les chercher.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Les relais voient l'adresse IP des clients qui s'y connectent : un relais qui garde la boîte aux lettres d'une conversation peut relier l'adresse qui dépose un paquet à celle qui vient le chercher. Un client continue de demander chaque boîte quotidienne pendant 10 jours. Voir [Limites](../start/limits.md#ce-que-voit-un-relais).

![L'onglet Réseau : un dessin de l'iPhone avec ce qui attend à côté et des chemins allumés vers quatre relais, Le réseau répond avec Synchroniser, un message en attente pour Sam qui expire dans 5 heures, et les relais utilisés](../../assets/screens/fr/network-light.png)

## État et synchronisation

Un dessin ouvre la page : votre iPhone, jusqu'à quatre des relais qu'il utilise, et un bloc pour chaque paquet qui attend, jusqu'à quinze. Les chemins sont allumés quand le réseau a répondu à la dernière synchronisation, pâles sinon. La forme d'un relais dit sa fiabilité, comme dans la liste plus bas. Le dessin ne dit pas quel relais a répondu ni lequel garde un message : votre iPhone ne montre pas ce qu'il ne sait pas.

Dessous, une phrase dit comment va le réseau, avec l'heure de la dernière synchronisation :

- **Le réseau répond**, **Pas encore synchronisé** ou **Synchronisation…**.
- **Aucun relais ne répond** : vos messages attendent sur cet iPhone, et Barking réessaie seul tant que l'app est ouverte. L'app peut dire pourquoi : voir [Quand aucun relais ne répond](#quand-aucun-relais-ne-répond).
- **Recherche d'autres relais…** : aucun relais n'a répondu, et l'app essaie ceux de la [liste de secours](#liste-de-secours).
- **Synchro impossible pour l'instant** : quelque chose sur cet iPhone a arrêté la synchronisation, par exemple sa base de données était occupée. Cela ne dit rien des relais. Vos messages attendent sur cet iPhone, et Barking réessaie seul tant que l'app est ouverte.
- **Aucun relais utilisé** : l'app connaît des relais, mais n'en utilise encore aucun. Une synchronisation peut en trouver un qui lui convienne.
- **Aucun relais** : ajoutez-en un, ou rétablissez ceux fournis avec l'app. D'ici là, rien ne peut partir.
- **Relais indisponibles** : l'app n'a pas pu lire sa liste de relais. Réessayez.

**Synchroniser** lance une synchronisation tout de suite : l'app dépose ce qui attend de partir, relève ce qui vous attend et envoie les accusés de réception. Elle se synchronise aussi d'elle-même tant qu'elle est ouverte. **Détails techniques**, en bas de la page, contient les lignes de la dernière synchronisation lancée depuis cette page, à son ouverture ou avec **Synchroniser**, et la date de la liste de modération.

## Quand aucun relais ne répond

Un message sous **Aucun relais ne répond** dit d'où semble venir le problème. Entre-temps, vos messages attendent sur cet iPhone.

| Message | Ce qu'il veut dire | Que faire |
|---|---|---|
| **Pas de connexion internet** | L'iPhone n'a pas de réseau. | Rien : l'app se synchronise dès que le réseau revient. |
| **Vérifie ta connexion** | Ni un relais, ni le site de la [liste de secours](#liste-de-secours) n'a répondu. Un Wi-Fi dont la page de connexion attend encore donne le même message. | Vérifiez la connexion, puis touchez **Réessayer**. |
| **Internet fonctionne, mais aucun relais ne répond…** | Le site a répondu, aucun relais ne l'a fait. Ce réseau bloque peut-être les relais, ou ils sont en panne. | Passez d'abord sur un autre réseau, puis touchez **Synchroniser**. Si cela ne suffit pas, touchez **Scanner le code QR d'un relais**. |

Les deux derniers viennent du téléchargement de la liste de secours, et valent 15 minutes. Quand l'iPhone change de réseau, **Internet fonctionne, mais aucun relais ne répond…** disparaît jusqu'au prochain téléchargement : les relais répondent peut-être sur celui-ci. **Scanner le code QR d'un relais** reste. Cette version ne les affiche jamais : elle ne télécharge pas encore de liste. Sans téléchargement récent (la liste est désactivée, ou son site a été contacté il y a trop peu de temps), la page affiche seulement **Aucun relais ne répond**. Le site peut aussi être bloqué alors que votre connexion fonctionne : **Vérifie ta connexion** est une piste, pas une preuve.

### Scanner le code QR d'un relais

Le code vient de quelqu'un dont Barking joint encore un relais :

1. **Sur son iPhone**, cette personne ouvre l'onglet Réseau, maintient le doigt sur un relais de la liste, puis touche **Afficher son code QR**.
2. **Sur le vôtre**, touchez **Scanner le code QR d'un relais** et visez le code. Si elle vous a plutôt envoyé le lien (**Partager ce relais**), copiez-le et touchez **Coller un lien de relais**.
3. **Confirmez.** L'app demande **Ajouter ce relais ?** et affiche son adresse. Touchez **Ajouter**.

L'app interroge alors ce relais, se synchronise, et dit ce qu'il en est : **Ce relais répond**, **Ce relais ne répond pas** (un autre répond), ou **Relais ajouté. Aucun relais ne répond pour l'instant, vérifie ta connexion.** Le relais reste dans la liste dans tous les cas. Dès qu'il répond, l'app trouve d'autres relais par lui.

**Scanner le code QR d'un relais** n'apparaît ici que si les relais semblent en cause. **+ Ajouter un relais** propose le même scan à tout moment.

## En attente

La carte sous **Synchroniser** dit combien de messages attendent, et montre les trois qui expirent en premier : pour qui, depuis quand, et le temps qu'il leur reste. Elle ne montre jamais leur texte. Une ligne compte ensuite les paquets de synchronisation. Touchez son titre pour ouvrir **En attente** : tout ce qui se trouve encore sur cet iPhone.

- **Vos messages** : chaque message, avec son destinataire, depuis combien de temps il attend et quand il expire. Faites-en glisser un, ou touchez **Sélectionner**, pour le supprimer, ou touchez **Tout annuler** pour tous. Supprimer un message ici l'annule : votre contact ne le recevra pas.
- **Synchronisation** : les accusés de réception pour vos contacts, les copies et mises à jour pour vos autres appareils, votre carte pour vos contacts. Barking les envoie seul, et ils ne se suppriment pas d'ici.

![En attente : un dessin de l'iPhone avec ce qui attend à côté, un message pour Sam avec le temps qu'il lui reste, les paquets de synchronisation, et Tout annuler](../../assets/screens/fr/pending-light.png)

## Relais utilisés

La liste montre les relais utilisés, avec leur fiabilité, leur pays et leur latence. Touchez-en un pour voir qui l'héberge et comment il se comporte avec cet iPhone :

- **Fiabilité** et **Latence**, mesurées par votre iPhone seul et envoyées à personne. Un relais qui échoue perd la confiance de votre iPhone, puis la regagne avec le temps. Vos messages sont toujours confiés à plusieurs relais à la fois.
- **Origine** : l'hébergeur et le pays que déclare le relais, comparés à la propre liste d'adresses de l'app, sans rien demander à personne.
- **Ce qu'il fait** : la place qui lui reste (**Remplissage**), combien de téléphones il peut encore réveiller (**Abonnements**), s'il joint son **Relais push**, et sa **Version**.
- **Adresses** : ses adresses IPv4 et IPv6.

Chaque lien **Qu'est-ce que ça veut dire ?** explique la valeur qui l'accompagne.

### Ajouter un relais

Touchez **+ Ajouter un relais** (**Ajouter un relais** quand il n'y en a aucun), puis indiquez l'**Identifiant** du relais (52 caractères) et son **Adresse** (`ip:port`), ou touchez **Scanner le code QR d'un relais** ou **Coller un lien de relais**. Touchez ensuite **Ajouter**. L'identifiant est ce qu'affiche `barking-node status` sur le relais (voir [Exploiter un relais](../server/operate.md)).

Ouvrir un lien `barking://node#…` sur l'iPhone demande directement **Ajouter ce relais ?**.

### Partager un relais

Maintenez le doigt sur un relais de la liste pour **Partager ce relais**, qui partage son lien, ou **Afficher son code QR**. La page du relais propose aussi **Partager ce relais**. Un autre téléphone peut alors ajouter le même relais.

### Retirer ou bloquer un relais

En bas de la page d'un relais :

- **Retirer** l'enlève de la liste. Un relais fourni avec l'app ne revient plus au lancement ; **Rétablir les nœuds par défaut** le fait revenir.
- **Bloquer ce nœud** coupe aussitôt tout contact avec lui. Ce qu'il garde pour vous est récupéré via les autres copies, et les réveils posés chez lui s'arrêtent. Les relais bloqués sont listés sous **Nœuds bloqués**.

Les deux actions demandent confirmation, et vous préviennent s'il resterait peu de relais utilisables. **Autres nœuds connus** liste les relais découverts sur le réseau que l'app n'utilise pas pour l'instant.

## Liste de secours

Quand aucun relais ne répond, l'app essaie les relais d'une liste signée. En général elle en a déjà une : les relais la transmettent après une synchronisation. Si aucun des relais de cette liste ne répond, l'app télécharge la liste sur www.nakocorp.com, essaie les relais qu'elle nomme, puis se synchronise à nouveau si l'un d'eux a répondu.

> [!NOTE]
> Cette version ne fait encore confiance à aucun signataire : elle ne demande pas de liste et ne contacte jamais le site. Tout ceci commence avec la version qui contient la clé d'un signataire.

- **Seulement quand aucun relais ne répond.** Tant qu'un relais répond, l'app ne contacte pas le site. Elle ne le fait que lorsqu'elle est ouverte, et quitter l'app arrête la recherche. Elle télécharge la liste au plus toutes les 6 heures après une liste valide et toutes les 15 minutes après un échec. **Synchroniser** et **Réessayer** suivent les mêmes délais.
- **Qui le voit.** GitHub, qui héberge le site, voit alors votre adresse IP et peut en déduire que vous utilisez Barking.
- **L'interrupteur.** **Liste de secours**, sous les relais, est activé par défaut. Désactivé, l'app ne contacte jamais le site, et la liste ne vient que des relais. Le désactiver arrête une recherche en cours. Il vaut pour cet iPhone, pas pour vos autres appareils.
- **Le compte.** [Transparence](settings.md#transparence) indique, pour chaque jour, combien de fois le site a été contacté.

Un relais que vous avez bloqué, ou un relais fourni avec l'app que vous avez retiré, n'est jamais contacté par ce chemin. La liste n'aide que si un relais qu'elle nomme est joignable : elle ne sert à rien sur un réseau qui bloque tout l'UDP. Voir [Sécurité](../security/index.md#la-liste-de-relais-signée).

## Pour la suite

- [Faire tourner un relais](../server/index.md).
- [Messages](messages.md#états-dacheminement) : ce que signifient les états d'acheminement.
